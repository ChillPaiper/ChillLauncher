//! Verify the actual Authenticode signer of a locked file, not just a
//! certificate found somewhere in the file's PKCS#7 certificate store.
#![cfg(windows)]
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    mem::size_of,
    os::windows::{ffi::OsStrExt, io::AsRawHandle},
    path::Path,
};
use windows_sys::Win32::Security::{Cryptography::*, WinTrust::*};

#[path = "path_lock.rs"]
pub(crate) mod path_lock;

pub fn lock_parent_dirs(path: &Path) -> Result<Vec<File>, String> {
    path_lock::pin_chain(path.parent().ok_or("Нет папки установщика")?, false)
}

fn trust(path: &Path, allowed: impl FnOnce(&CERT_CONTEXT) -> bool) -> Result<File, String> {
    let _parents = lock_parent_dirs(path)?;
    let file = path_lock::locked_read(path)?;
    let name: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: name.as_ptr(),
        hFile: file.as_raw_handle(),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT | WTD_DISABLE_MD2_MD4,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // All buffers and the handle live through verification and state teardown.
    // The signer and its certificate are borrowed only while the state is open.
    let (code, valid) = unsafe {
        let code = WinVerifyTrust(-1isize as _, &mut action, (&raw mut data).cast());
        let signer = if code == 0 && !data.hWVTStateData.is_null() {
            let provider = WTHelperProvDataFromStateData(data.hWVTStateData);
            (!provider.is_null()).then(|| WTHelperGetProvSignerFromChain(provider, 0, 0, 0))
        } else { None };
        let valid = signer.filter(|p| !p.is_null())
            .and_then(|p| WTHelperGetProvCertFromChain(p, 0).as_ref())
            .and_then(|cert| cert.pCert.as_ref())
            .is_some_and(allowed);
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(-1isize as _, &mut action, (&raw mut data).cast());
        (code, valid)
    };
    if code != 0 { return Err(format!("Windows не подтвердила подпись установщика (0x{code:08X})")); }
    if !valid { return Err("Неизвестный издатель установщика".into()); }
    Ok(file)
}

/// Pin the SHA-256 digest of the DER leaf signing certificate.
/// Hold the returned handle and the parent locks through process creation.
#[allow(dead_code)]
pub fn verified_sha256(path:&Path, thumbprint_hex:&str) -> Result<File,String> {
    if thumbprint_hex.len()!=64 || !thumbprint_hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("Некорректный отпечаток сертификата обновлений".into());
    }
    trust(path,|cert| {
        if cert.pbCertEncoded.is_null() || cert.cbCertEncoded == 0 {return false;}
        // The certificate buffer belongs to the validated WinTrust state.
        let der = unsafe { std::slice::from_raw_parts(cert.pbCertEncoded,cert.cbCertEncoded as usize) };
        format!("{:x}",Sha256::digest(der)).eq_ignore_ascii_case(thumbprint_hex)
    })
}

#[allow(dead_code)]
pub fn verified_publisher(path: &Path, expected: &str) -> Result<File,String> {
    trust(path, |cert| {
        [szOID_COMMON_NAME, szOID_ORGANIZATION_NAME].into_iter().all(|oid| {
            let mut s = [0u16; 512];
            let n = unsafe {
                CertGetNameStringW(cert,CERT_NAME_ATTR_TYPE,0,oid.cast(),s.as_mut_ptr(),s.len() as u32)
            } as usize;
            n > 1 && n <= s.len() && s[..n-1].iter().copied().eq(expected.encode_utf16())
        })
    })
}
