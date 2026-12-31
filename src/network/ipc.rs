//! Windows Named Pipe IPC client & server with `PIPE_REJECT_REMOTE_CLIENTS`,
//! owning-user-SID SDDL ACL, and strict 4 MiB frame cap. Uses direct Win32 bindings (zero extra crate features).

#![allow(dead_code)]

use crate::network::core::{IpcRequest, IpcResponse, MAX_IPC_MSG_BYTES};
use std::io::{BufRead, BufReader, Read, Write};

pub fn send_request(pipe_name: &str, req: &IpcRequest) -> Result<IpcResponse, String> {
    let mut last_err = String::new();
    let mut file_opt = None;
    for attempt in 0..10 {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(pipe_name)
        {
            Ok(f) => {
                file_opt = Some(f);
                break;
            }
            Err(e) => {
                let code = e.raw_os_error().unwrap_or(0);
                last_err = format!(
                    "Layanan Sorela Network Service belum terpasang atau tidak berjalan (os={code})."
                );
                // The single-instance server closes the previous handle before
                // recreating the pipe. A request in that interval sees FILE_NOT_FOUND
                // rather than PIPE_BUSY. Only retry opening, never resend a payload.
                if matches!(code, 2 | 231) && attempt < 9 {
                    std::thread::sleep(std::time::Duration::from_millis(2 * (attempt + 1)));
                    continue;
                }
                break;
            }
        }
    }
    let mut file = file_opt.ok_or(last_err)?;
    let mut payload = serde_json::to_vec(req).map_err(|e| e.to_string())?;
    if payload.len() > MAX_IPC_MSG_BYTES {
        return Err("Permintaan IPC melebihi batas ukuran.".into());
    }
    payload.push(b'\n');
    file.write_all(&payload).map_err(|e| e.to_string())?;
    file.flush().map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(file).take(MAX_IPC_MSG_BYTES as u64 + 1);
    let mut line = String::new();
    let n = reader.read_line(&mut line).map_err(|e| e.to_string())?;
    if n == 0 || line.len() > MAX_IPC_MSG_BYTES {
        return Err("Respons layanan kosong atau melebihi batas ukuran.".into());
    }
    serde_json::from_str(line.trim()).map_err(|e| format!("Respons layanan tidak valid: {e}"))
}

#[cfg(target_os = "windows")]
pub fn run_pipe_server<F>(pipe_name: &str, owner_sid: &str, mut handler: F) -> Result<(), String>
where
    F: FnMut(IpcRequest) -> IpcResponse,
{
    run_pipe_server_limited(pipe_name, owner_sid, None, &mut handler)
}

#[cfg(target_os = "windows")]
pub fn run_pipe_server_limited<F>(
    pipe_name: &str,
    owner_sid: &str,
    max_requests: Option<u64>,
    handler: &mut F,
) -> Result<(), String>
where
    F: FnMut(IpcRequest) -> IpcResponse,
{
    use std::{ffi::c_void, ptr::null_mut};

    const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
    const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
    const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
    const PIPE_WAIT: u32 = 0x0000_0000;
    const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x0000_0008;
    const INVALID_HANDLE_VALUE: *mut c_void = (-1isize) as *mut c_void;

    #[repr(C)]
    struct SecurityAttributes {
        n_length: u32,
        lp_security_descriptor: *mut c_void,
        b_inherit_handle: i32,
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            string_security_descriptor: *const u16,
            string_sd_revision: u32,
            security_descriptor: *mut *mut c_void,
            security_descriptor_size: *mut u32,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateNamedPipeW(
            lp_name: *const u16,
            dw_open_mode: u32,
            dw_pipe_mode: u32,
            n_max_instances: u32,
            n_out_buffer_size: u32,
            n_in_buffer_size: u32,
            n_default_time_out: u32,
            lp_security_attributes: *const SecurityAttributes,
        ) -> *mut c_void;
        fn ConnectNamedPipe(h_named_pipe: *mut c_void, lp_overlapped: *mut c_void) -> i32;
        fn DisconnectNamedPipe(h_named_pipe: *mut c_void) -> i32;
        fn ReadFile(
            h_file: *mut c_void,
            lp_buffer: *mut u8,
            n_number_of_bytes_to_read: u32,
            lp_number_of_bytes_read: *mut u32,
            lp_overlapped: *mut c_void,
        ) -> i32;
        fn WriteFile(
            h_file: *mut c_void,
            lp_buffer: *const u8,
            n_number_of_bytes_to_write: u32,
            lp_number_of_bytes_written: *mut u32,
            lp_overlapped: *mut c_void,
        ) -> i32;
        fn FlushFileBuffers(h_file: *mut c_void) -> i32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
        fn LocalFree(hmem: *mut c_void) -> *mut c_void;
    }

    // SDDL: Only SYSTEM and the specified local account may use the pipe.
    if !owner_sid.starts_with("S-1-")
        || !owner_sid[4..]
            .split('-')
            .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err("SID pemilik layanan tidak valid.".into());
    }
    let sddl = format!("D:P(A;;GA;;;SY)(A;;GRGW;;;{owner_sid})");
    let sddl_w: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
    let pipe_w: Vec<u16> = pipe_name.encode_utf16().chain(std::iter::once(0)).collect();

    let mut handled: u64 = 0;
    loop {
        if let Some(max) = max_requests
            && handled >= max
        {
            return Ok(());
        }
        let mut sd_ptr: *mut c_void = null_mut();
        let ok_sd = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl_w.as_ptr(),
                1,
                &mut sd_ptr,
                null_mut(),
            )
        };
        if ok_sd == 0 || sd_ptr.is_null() {
            return Err("Windows tidak dapat membatasi akses layanan.".into());
        }
        let sa = SecurityAttributes {
            n_length: std::mem::size_of::<SecurityAttributes>() as u32,
            lp_security_descriptor: sd_ptr,
            b_inherit_handle: 0,
        };
        let h = unsafe {
            CreateNamedPipeW(
                pipe_w.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                65_536,
                65_536,
                5000,
                &sa,
            )
        };
        if !sd_ptr.is_null() {
            unsafe {
                LocalFree(sd_ptr);
            }
        }
        if h == INVALID_HANDLE_VALUE || h.is_null() {
            return Err("Gagal membuat named pipe layanan Sorela Network.".into());
        }
        let connected = unsafe { ConnectNamedPipe(h, null_mut()) != 0 };
        if connected || std::io::Error::last_os_error().raw_os_error() == Some(535) {
            let mut buf = vec![0u8; 65_536];
            let mut acc = Vec::new();
            loop {
                let mut read = 0u32;
                let ok = unsafe {
                    ReadFile(h, buf.as_mut_ptr(), buf.len() as u32, &mut read, null_mut())
                };
                if ok == 0 || read == 0 {
                    break;
                }
                if acc.len() + read as usize > MAX_IPC_MSG_BYTES {
                    break;
                }
                acc.extend_from_slice(&buf[..read as usize]);
                if let Some(pos) = acc.iter().position(|&b| b == b'\n') {
                    let line = &acc[..pos];
                    let resp = match serde_json::from_slice::<IpcRequest>(line) {
                        Ok(req) => handler(req),
                        Err(e) => IpcResponse::Error {
                            code: "bad_request".into(),
                            message: format!("Format IPC tidak valid: {e}"),
                            generation: 0,
                        },
                    };
                    if let Ok(mut raw) = serde_json::to_vec(&resp) {
                        raw.push(b'\n');
                        let mut written = 0u32;
                        unsafe {
                            let _ = WriteFile(
                                h,
                                raw.as_ptr(),
                                raw.len() as u32,
                                &mut written,
                                null_mut(),
                            );
                            let _ = FlushFileBuffers(h);
                        }
                    }
                    break;
                }
            }
            handled = handled.saturating_add(1);
        }
        unsafe {
            let _ = DisconnectNamedPipe(h);
            CloseHandle(h);
        }
    }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;
    use crate::network::core::{NETWORK_APP_VERSION, NETWORK_PROTO_VERSION, pipe_name_for_key};

    #[test]
    fn named_pipe_roundtrip_enforces_proto_version() {
        let sid = crate::network::windows_net::current_user_sid_string();
        let key = format!("S-1-5-21-TEST-{}", std::process::id());
        let pipe = pipe_name_for_key(&key);
        let pipe_srv = pipe.clone();
        let thr = std::thread::spawn(move || {
            let mut h = |req: IpcRequest| match req {
                IpcRequest::Hello { proto_version, .. } => IpcResponse::HelloAck {
                    proto_version: NETWORK_PROTO_VERSION,
                    service_version: NETWORK_APP_VERSION.into(),
                    compatible: proto_version == NETWORK_PROTO_VERSION,
                    reason: if proto_version == NETWORK_PROTO_VERSION {
                        String::new()
                    } else {
                        "mismatch".into()
                    },
                    generation: 1,
                },
                _ => IpcResponse::Error {
                    code: "unexpected".into(),
                    message: "unexpected".into(),
                    generation: 1,
                },
            };
            run_pipe_server_limited(&pipe_srv, &sid, Some(33), &mut h).unwrap();
        });
        std::thread::sleep(std::time::Duration::from_millis(120));
        let ok = send_request(
            &pipe,
            &IpcRequest::Hello {
                proto_version: NETWORK_PROTO_VERSION,
                app_version: NETWORK_APP_VERSION.into(),
                instance_id: "t1".into(),
            },
        )
        .unwrap();
        assert!(matches!(
            ok,
            IpcResponse::HelloAck {
                compatible: true,
                ..
            }
        ));
        for _ in 0..32 {
            let bad = send_request(
                &pipe,
                &IpcRequest::Hello {
                    proto_version: 999,
                    app_version: "9.9.9".into(),
                    instance_id: "t2".into(),
                },
            )
            .unwrap();
            assert!(matches!(
                bad,
                IpcResponse::HelloAck {
                    compatible: false,
                    ..
                }
            ));
        }
        thr.join().unwrap();
    }
}
