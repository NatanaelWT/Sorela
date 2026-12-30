//! Windows Named Pipe IPC client & server with `PIPE_REJECT_REMOTE_CLIENTS`,
//! owning-user-SID SDDL ACL, and strict 4 MiB frame cap. Uses direct Win32 bindings (zero extra crate features).

#![allow(dead_code)]

use crate::network::core::{IpcRequest, IpcResponse, MAX_IPC_MSG_BYTES};
use std::io::{BufRead, BufReader, Write};

pub fn send_request(pipe_name: &str, req: &IpcRequest) -> Result<IpcResponse, String> {
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(pipe_name)
        .map_err(|_| "Layanan Sorela Network Service belum terpasang atau tidak berjalan.".to_string())?;
    let mut payload = serde_json::to_vec(req).map_err(|e| e.to_string())?;
    if payload.len() > MAX_IPC_MSG_BYTES {
        return Err("Permintaan IPC melebihi batas ukuran.".into());
    }
    payload.push(b'\n');
    file.write_all(&payload).map_err(|e| e.to_string())?;
    file.flush().map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(file);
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

    // SDDL: Allow SYSTEM (SY), Built-in Administrators (BA), and ONLY the exact owning user SID!
    let sddl = if owner_sid.starts_with("S-1-") {
        format!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{owner_sid})")
    } else {
        "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;CO)".to_string()
    };
    let sddl_w: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
    let pipe_w: Vec<u16> = pipe_name.encode_utf16().chain(std::iter::once(0)).collect();

    loop {
        let mut sd_ptr: *mut c_void = null_mut();
        let ok_sd = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl_w.as_ptr(), 1, &mut sd_ptr, null_mut())
        };
        let sa = SecurityAttributes {
            n_length: std::mem::size_of::<SecurityAttributes>() as u32,
            lp_security_descriptor: if ok_sd != 0 { sd_ptr } else { null_mut() },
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
                let ok = unsafe { ReadFile(h, buf.as_mut_ptr(), buf.len() as u32, &mut read, null_mut()) };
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
                            let _ = WriteFile(h, raw.as_ptr(), raw.len() as u32, &mut written, null_mut());
                            let _ = FlushFileBuffers(h);
                        }
                    }
                    break;
                }
            }
        }
        unsafe {
            let _ = DisconnectNamedPipe(h);
            CloseHandle(h);
        }
    }
}
