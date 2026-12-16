//! Explicit loading of trusted native code. Module ownership extends through destroy.
use super::{abi::TbPartV1Descriptor, static_adapter, PartPlugin};
use std::{
    ffi::{c_char, c_int, c_void, CStr, CString},
    os::unix::ffi::OsStrExt,
    path::Path,
    sync::Arc,
};
#[link(name = "dl")]
unsafe extern "C" {
    fn dlopen(path: *const c_char, flags: c_int) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
}
struct NativeLibrary(*mut c_void);
unsafe impl Send for NativeLibrary {}
unsafe impl Sync for NativeLibrary {}
impl Drop for NativeLibrary {
    fn drop(&mut self) {
        unsafe { dlclose(self.0) };
    }
}
fn error() -> String {
    let e = unsafe { dlerror() };
    if e.is_null() {
        "dlopen/dlsym failed".into()
    } else {
        unsafe { CStr::from_ptr(e) }.to_string_lossy().into_owned()
    }
}
pub struct NativePartPlugin;
impl NativePartPlugin {
    /// # Safety
    /// The library executes in-process and must honor the C ABI, including span
    /// lifetimes and independent instances that may run on different threads.
    pub unsafe fn load(path: &Path) -> Result<Arc<PartPlugin>, String> {
        let path = path.canonicalize().map_err(|e| e.to_string())?;
        let sha =
            crate::adapters::json::sha256_hex(&std::fs::read(&path).map_err(|e| e.to_string())?);
        let name = CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let h = unsafe { dlopen(name.as_ptr(), 2) };
        if h.is_null() {
            return Err(error());
        }
        let owner = Arc::new(NativeLibrary(h));
        let p = unsafe { dlsym(h, c"tb_part_v1_get_descriptor".as_ptr()) };
        if p.is_null() {
            return Err(error());
        }
        let get: unsafe extern "C" fn() -> *const TbPartV1Descriptor =
            unsafe { std::mem::transmute(p) };
        unsafe { static_adapter::load(get(), &sha, owner) }
    }
}
