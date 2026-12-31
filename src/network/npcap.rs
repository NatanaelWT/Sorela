//! Optional Npcap reader for the verified Windows hotspot adapter.

use std::ffi::{CString, OsString, c_char, c_int, c_long, c_void};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::ptr;
use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

const MAX_FRAME: usize = 262_144;

#[repr(C)]
struct Filter {
    len: u32,
    instructions: *mut c_void,
}

#[repr(C)]
struct PacketHeader {
    seconds: c_long,
    micros: c_long,
    captured: u32,
    original: u32,
}

struct Library(HMODULE);

impl Drop for Library {
    fn drop(&mut self) {
        unsafe { FreeLibrary(self.0) };
    }
}

pub(super) struct Npcap {
    open_live: unsafe extern "C" fn(*const c_char, c_int, c_int, c_int, *mut c_char) -> *mut c_void,
    close: unsafe extern "C" fn(*mut c_void),
    datalink: unsafe extern "C" fn(*mut c_void) -> c_int,
    compile: unsafe extern "C" fn(*mut c_void, *mut Filter, *const c_char, c_int, u32) -> c_int,
    setfilter: unsafe extern "C" fn(*mut c_void, *mut Filter) -> c_int,
    freecode: unsafe extern "C" fn(*mut Filter),
    setnonblock: unsafe extern "C" fn(*mut c_void, c_int, *mut c_char) -> c_int,
    next_ex: unsafe extern "C" fn(*mut c_void, *mut *const PacketHeader, *mut *const u8) -> c_int,
    _library: Library,
}

impl Npcap {
    pub(super) fn load() -> Option<Self> {
        let mut system = [0u16; 260];
        let len = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) } as usize;
        if len == 0 || len >= system.len() {
            return None;
        }
        let path = PathBuf::from(OsString::from_wide(&system[..len])).join("Npcap\\wpcap.dll");
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let module = unsafe {
            LoadLibraryExW(
                wide.as_ptr(),
                ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if module.is_null() {
            return None;
        }
        let library = Library(module);
        // The function-pointer types below match the Npcap C ABI on Windows.
        macro_rules! symbol {
            ($name:literal) => {
                unsafe { std::mem::transmute(GetProcAddress(module, $name.as_ptr())?) }
            };
        }
        Some(Self {
            open_live: symbol!(b"pcap_open_live\0"),
            close: symbol!(b"pcap_close\0"),
            datalink: symbol!(b"pcap_datalink\0"),
            compile: symbol!(b"pcap_compile\0"),
            setfilter: symbol!(b"pcap_setfilter\0"),
            freecode: symbol!(b"pcap_freecode\0"),
            setnonblock: symbol!(b"pcap_setnonblock\0"),
            next_ex: symbol!(b"pcap_next_ex\0"),
            _library: library,
        })
    }

    pub(super) fn open(&self, guid: &str, macs: &[[u8; 6]]) -> Result<Reader<'_>, String> {
        if macs.is_empty() {
            return Err("Npcap memerlukan filter perangkat berizin.".into());
        }
        let adapter = CString::new(format!(
            r"\Device\NPF_{{{}}}",
            guid.trim_matches(['{', '}']).to_ascii_uppercase()
        ))
        .map_err(|_| "Identitas adaptor hotspot tidak valid.")?;
        let expression = macs
            .iter()
            .map(|&mac| format!("ether host {}", crate::network::pcapng::format_mac(mac)))
            .collect::<Vec<_>>()
            .join(" or ");
        let filter = CString::new(expression).map_err(|_| "Filter Npcap tidak valid.")?;
        let mut error = [0; 256];
        let handle = unsafe {
            (self.open_live)(
                adapter.as_ptr(),
                MAX_FRAME as c_int,
                0,
                50,
                error.as_mut_ptr(),
            )
        };
        if handle.is_null() {
            return Err("Npcap tidak dapat membuka adaptor hotspot.".into());
        }
        let reader = Reader { handle, api: self };
        if unsafe { (self.datalink)(handle) }
            != i32::from(crate::network::pcapng::LINKTYPE_ETHERNET)
        {
            return Err("Format paket adaptor hotspot tidak didukung Npcap.".into());
        }
        let mut program = Filter {
            len: 0,
            instructions: ptr::null_mut(),
        };
        if unsafe { (self.compile)(handle, &mut program, filter.as_ptr(), 1, u32::MAX) } != 0 {
            return Err("Npcap tidak dapat menyiapkan filter perangkat berizin.".into());
        }
        let attached = unsafe {
            let result = (self.setfilter)(handle, &mut program);
            (self.freecode)(&mut program);
            result == 0
        };
        if !attached || unsafe { (self.setnonblock)(handle, 1, error.as_mut_ptr()) } != 0 {
            return Err("Npcap tidak dapat mengaktifkan pembacaan dengan filter perangkat.".into());
        }
        Ok(reader)
    }
}

pub(super) struct Reader<'a> {
    handle: *mut c_void,
    api: &'a Npcap,
}

impl Reader<'_> {
    pub(super) fn next_packet(&mut self) -> Result<Option<(i64, u32, &[u8])>, String> {
        let mut header = ptr::null();
        let mut data = ptr::null();
        match unsafe { (self.api.next_ex)(self.handle, &mut header, &mut data) } {
            0 => Ok(None),
            1 if !header.is_null() && !data.is_null() => {
                let header = unsafe { &*header };
                let len = header.captured as usize;
                if len > MAX_FRAME || header.captured > header.original {
                    return Err("Npcap mengembalikan panjang paket yang tidak valid.".into());
                }
                let timestamp = i64::from(header.seconds) * 1_000_000 + i64::from(header.micros);
                // The returned slice cannot outlive this borrow or the next read.
                let bytes = unsafe { std::slice::from_raw_parts(data, len) };
                Ok(Some((timestamp, header.original, bytes)))
            }
            _ => Err("Npcap berhenti membaca dari adaptor hotspot.".into()),
        }
    }
}

impl Drop for Reader<'_> {
    fn drop(&mut self) {
        unsafe { (self.api.close)(self.handle) };
    }
}
