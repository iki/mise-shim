//! The tiny Windows template loads one shared resolver into this process.
//! The default build links the same resolver statically for tests and portability.
#![cfg_attr(all(feature = "tiny", not(test)), no_std, no_main)]

#[cfg(not(all(feature = "tiny", test)))]
fn keep_mise_tags() {
    core::hint::black_box(b"mise generated native shim v1\n");
    core::hint::black_box(b"mise-shim-version:2026.12.21\n");
}

#[cfg(not(feature = "tiny"))]
fn main() {
    keep_mise_tags();
    std::process::exit(mise_shim_core::mise_shim_run());
}

#[cfg(all(feature = "tiny", not(test)))]
mod tiny {
    use core::ffi::{c_char, c_void};
    include!(concat!(env!("OUT_DIR"), "/core_path.rs"));

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryExW(path: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
        fn GetStdHandle(id: u32) -> *mut c_void;
        fn WriteFile(
            handle: *mut c_void,
            buf: *const u8,
            len: u32,
            written: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn ExitProcess(code: u32) -> !;
    }

    #[panic_handler]
    fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
        unsafe { ExitProcess(1) }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn shim_start() -> ! {
        super::keep_mise_tags();
        // CORE is an absolute, NUL-terminated UTF-16 path set by build.rs.
        // Resolve imports only from system32. Never look for the DLL in a
        // project, next to a task stub, or on an inherited PATH.
        unsafe {
            let module = LoadLibraryExW(CORE.as_ptr(), core::ptr::null_mut(), 0x800);
            if !module.is_null() {
                let entry = GetProcAddress(module, c"mise_shim_run".as_ptr());
                if !entry.is_null() {
                    // The resolver exports this system ABI with no parameters.
                    let run: extern "system" fn() -> i32 = core::mem::transmute(entry);
                    ExitProcess(run() as u32);
                }
            }
            let msg=b"mise-shim: cannot load mise_shim_core.dll. Reinstall the matching launcher and DLL.\r\n";
            let mut written = 0;
            WriteFile(
                GetStdHandle(-12i32 as u32),
                msg.as_ptr(),
                msg.len() as u32,
                &mut written,
                core::ptr::null_mut(),
            );
            ExitProcess(126)
        }
    }
}
