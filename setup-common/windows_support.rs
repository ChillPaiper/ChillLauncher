//! Windows installation helpers. Do not locate trusted programs using PATH or WINDIR.
#![cfg(windows)]
use std::{
    ffi::OsString,
    fs::{self, File},
    io,
    mem::size_of,
    os::windows::{ffi::{OsStrExt, OsStringExt}, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG},
        SECURITY_ATTRIBUTES,
    },
    Storage::FileSystem::{CreateDirectoryW, FILE_FLAG_OPEN_REPARSE_POINT},
    System::{
        LibraryLoader::{SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32},
        SystemInformation::{GetSystemDirectoryW, GetSystemWindowsDirectoryW},
    },
};

use super::path_lock;

pub fn use_system_dlls() -> bool {
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) != 0 }
}

fn trusted_folder(get: unsafe extern "system" fn(*mut u16,u32)->u32) -> Result<PathBuf,String> {
    let mut buffer = vec![0u16; 32768];
    let len = unsafe { get(buffer.as_mut_ptr(),buffer.len() as u32) } as usize;
    if len == 0 || len >= buffer.len() { return Err("Не удалось определить системную папку Windows".into()); }
    Ok(PathBuf::from(OsString::from_wide(&buffer[..len])))
}

pub fn system_dir() -> Result<PathBuf,String> {
    trusted_folder(GetSystemDirectoryW)
}

pub fn windows_dir() -> Result<PathBuf,String> {
    trusted_folder(GetSystemWindowsDirectoryW)
}

pub fn create_new(path: &Path) -> Result<File,String> {
    File::options().write(true).create_new(true).share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path).map_err(|e| e.to_string())
}

pub fn unique_id() -> Result<String,String> {
    let mut bytes=[0u8;16];
    if unsafe { BCryptGenRandom(null_mut(),bytes.as_mut_ptr(),bytes.len() as u32,BCRYPT_USE_SYSTEM_PREFERRED_RNG) } != 0 {
        return Err("Ошибка генератора случайных чисел Windows".into());
    }
    Ok(format!("{:032x}",u128::from_le_bytes(bytes)))
}

/// The DACL is applied by CreateDirectoryW at creation, not after opening a
/// user-writable directory. Deny rename of this folder and its parents.
pub struct PrivateDir {
    path: PathBuf,
    lock: Option<File>,
    _parents: Vec<File>,
    keep: bool,
}
impl PrivateDir {
    pub fn new(parent:&Path,admin_only:bool) -> Result<Self,String> {
        let parents=path_lock::pin_chain(parent,false)?;
        let path=parent.join(format!("chill-{}",unique_id()?));
        let wide:Vec<_>=path.as_os_str().encode_wide().chain(Some(0)).collect();
        let dacl=if admin_only {
            "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"
        } else {
            "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;OW)"
        };
        let sddl:Vec<_>=dacl.encode_utf16().chain(Some(0)).collect();
        // Windows allocates the descriptor. Free it on both creation outcomes.
        unsafe {
            let mut descriptor=null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut descriptor, null_mut())==0 {
                return Err(io::Error::last_os_error().to_string());
            }
            let sa=SECURITY_ATTRIBUTES { nLength:size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor:descriptor,bInheritHandle:0 };
            let ok=CreateDirectoryW(wide.as_ptr(),&sa);
            let error=io::Error::last_os_error();
            LocalFree(descriptor);
            if ok==0 {return Err(error.to_string());}
        }
        let lock=path_lock::pin_dir(&path).map_err(|e| e.to_string())?;
        Ok(Self{path, lock:Some(lock), _parents:parents, keep:false})
    }
    pub fn path(&self)->&Path {&self.path}
    #[allow(dead_code)]
    pub fn keep(mut self) {self.keep=true}
}
impl Drop for PrivateDir {
    fn drop(&mut self) {
        drop(self.lock.take());
        if !self.keep { let _=fs::remove_dir_all(&self.path); }
    }
}
