//! File operations shared by the native Unix and Windows clients.
use std::fs::{self, File};
use std::io;
use std::path::Path;

pub fn private_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)?;
    }
    #[cfg(windows)]
    if !path.exists() {
        fs::create_dir_all(path)?;
        windows::protect_path(path)?;
    }
    if !private_path(path, true)? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Application directory is not private",
        ));
    }
    Ok(())
}

pub fn private_path(path: &Path, directory: bool) -> io::Result<bool> {
    let info = fs::symlink_metadata(path)?;
    if info.is_symlink() || (directory && !info.is_dir()) || (!directory && !info.is_file()) {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(info.mode() & 0o077 == 0 && (directory || info.nlink() == 1))
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if info.file_attributes() & 0x400 != 0 {
            return Ok(false);
        }
        Ok(windows::private_acl(path)? && (directory || single_file(path)?))
    }
}

pub fn protect_file(file: &File) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))
    }
    #[cfg(windows)]
    {
        windows::protect_file(file)
    }
}

pub fn protect_created_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
    }
    #[cfg(windows)]
    {
        windows::protect_path(path)
    }
}

pub fn rename_directory_noclobber(source: &Path, destination: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        Ok(rustix::fs::renameat_with(
            rustix::fs::CWD,
            source,
            rustix::fs::CWD,
            destination,
            rustix::fs::RenameFlags::NOREPLACE,
        )?)
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let source: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
        let destination: Vec<u16> = destination
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        if unsafe {
            windows_sys::Win32::Storage::FileSystem::MoveFileExW(
                source.as_ptr(),
                destination.as_ptr(),
                0,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

pub fn single_file(path: &Path) -> io::Result<bool> {
    let info = fs::symlink_metadata(path)?;
    if !info.is_file() || info.is_symlink() {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(info.nlink() == 1)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if info.file_attributes() & 0x400 != 0 {
            return Ok(false);
        }
        Ok(windows::information(&File::open(path)?)?.nNumberOfLinks == 1)
    }
}

pub fn same_file(path: &Path, file: &File) -> io::Result<bool> {
    if !single_file(path)? {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let a = fs::metadata(path)?;
        let b = file.metadata()?;
        Ok((a.dev(), a.ino()) == (b.dev(), b.ino()))
    }
    #[cfg(windows)]
    {
        let a = windows::information(&File::open(path)?)?;
        let b = windows::information(file)?;
        Ok((a.dwVolumeSerialNumber, a.nFileIndexHigh, a.nFileIndexLow)
            == (b.dwVolumeSerialNumber, b.nFileIndexHigh, b.nFileIndexLow))
    }
}

/// Reopen the existing snapshot with an independent cursor; never reopen its source path.
pub fn reopen(file: &File) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        File::open(format!("/proc/self/fd/{}", file.as_raw_fd()))
    }
    #[cfg(windows)]
    {
        windows::reopen(file)
    }
}

pub fn temporary_file(directory: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        tempfile::tempfile_in(directory)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::*;
        // tempfile's default anonymous Windows handle has share_mode(0), which
        // prevents independent readers. Keep delete-on-close while allowing
        // ReOpenFile; the private parent prevents access by other accounts.
        let temporary = tempfile::Builder::new()
            .prefix(".tgrust-")
            .make_in(directory, |path| {
                fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create_new(true)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                    .custom_flags(
                        FILE_ATTRIBUTE_TEMPORARY
                            | FILE_ATTRIBUTE_HIDDEN
                            | FILE_FLAG_DELETE_ON_CLOSE,
                    )
                    .open(path)
            })?;
        let (file, path) = temporary.into_parts();
        // Retain the kernel's delete-on-close lifetime rather than unlinking
        // the name now: delete-pending handles cannot be reopened on Windows.
        let _ = path.keep().map_err(|error| error.error)?;
        Ok(file)
    }
}

pub trait ReadAt {
    fn read_exact_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<()>;
}

impl ReadAt for File {
    fn read_exact_at(&self, mut buffer: &mut [u8], mut offset: u64) -> io::Result<()> {
        while !buffer.is_empty() {
            #[cfg(unix)]
            let length = std::os::unix::fs::FileExt::read_at(self, buffer, offset)?;
            #[cfg(windows)]
            let length = std::os::windows::fs::FileExt::seek_read(&reopen(self)?, buffer, offset)?;
            if length == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            offset += length as u64;
            buffer = &mut buffer[length..];
        }
        Ok(())
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle},
    };
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, LocalFree},
        Security::{Authorization::*, *},
        Storage::FileSystem::*,
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };

    struct Local(*mut core::ffi::c_void);
    impl Drop for Local {
        fn drop(&mut self) {
            unsafe {
                LocalFree(self.0);
            }
        }
    }

    fn checked(result: i32) -> io::Result<()> {
        if result == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    fn sid_text(sid: PSID) -> io::Result<String> {
        let mut text = null_mut();
        unsafe {
            checked(ConvertSidToStringSidW(sid, &mut text))?;
        }
        let _allocation = Local(text.cast());
        let mut length = 0;
        unsafe {
            while *text.add(length) != 0 {
                length += 1;
            }
            Ok(String::from_utf16_lossy(std::slice::from_raw_parts(
                text, length,
            )))
        }
    }

    fn user_sid() -> io::Result<String> {
        let mut token: HANDLE = null_mut();
        unsafe {
            checked(OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_QUERY,
                &mut token,
            ))?;
        }
        let result = (|| {
            let mut length = 0;
            unsafe {
                GetTokenInformation(token, TokenUser, null_mut(), 0, &mut length);
            }
            let mut buffer = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
            unsafe {
                checked(GetTokenInformation(
                    token,
                    TokenUser,
                    buffer.as_mut_ptr().cast(),
                    length,
                    &mut length,
                ))?;
                sid_text((*(buffer.as_ptr().cast::<TOKEN_USER>())).User.Sid)
            }
        })();
        unsafe {
            CloseHandle(token);
        }
        result
    }

    fn descriptor() -> io::Result<Local> {
        let text: Vec<u16> = format!("D:P(A;OICI;FA;;;{})(A;OICI;FA;;;SY)", user_sid()?)
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut descriptor = null_mut();
        unsafe {
            checked(ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text.as_ptr(),
                1,
                &mut descriptor,
                null_mut(),
            ))?;
        }
        Ok(Local(descriptor))
    }

    fn dacl(descriptor: &Local) -> io::Result<*mut ACL> {
        let (mut present, mut defaulted, mut acl) = (0, 0, null_mut());
        unsafe {
            checked(GetSecurityDescriptorDacl(
                descriptor.0,
                &mut present,
                &mut acl,
                &mut defaulted,
            ))?;
        }
        if present == 0 || acl.is_null() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(acl)
    }

    pub fn protect_path(path: &Path) -> io::Result<()> {
        let mut path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let descriptor = descriptor()?;
        let error = unsafe {
            SetNamedSecurityInfoW(
                path.as_mut_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                dacl(&descriptor)?,
                null(),
            )
        };
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        Ok(())
    }

    pub fn protect_file(file: &File) -> io::Result<()> {
        // New files inherit the protected parent DACL. Anonymous/delete-pending
        // files cannot acquire WRITE_DAC through ReOpenFile, so verify the real
        // handle instead of trying to chmod it or reopening a pathname.
        let (mut acl, mut descriptor) = (null_mut(), null_mut());
        let error = unsafe {
            GetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut acl,
                null_mut(),
                &mut descriptor,
            )
        };
        let _allocation = Local(descriptor);
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        if trusted_acl(acl)? {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "File does not inherit a private DACL",
            ))
        }
    }

    pub fn private_acl(path: &Path) -> io::Result<bool> {
        let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let (mut acl, mut descriptor) = (null_mut(), null_mut());
        let error = unsafe {
            GetNamedSecurityInfoW(
                path.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut acl,
                null_mut(),
                &mut descriptor,
            )
        };
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        let _allocation = Local(descriptor);
        trusted_acl(acl)
    }

    fn trusted_acl(acl: *mut ACL) -> io::Result<bool> {
        if acl.is_null() {
            return Ok(false);
        }
        let user = user_sid()?;
        // Permit only the current account and Windows' privileged OS principals.
        // In particular, an inherited Users/Everyone grant is not considered private.
        for index in 0..unsafe { (*acl).AceCount } {
            let mut ace = null_mut();
            unsafe {
                checked(GetAce(acl, u32::from(index), &mut ace))?;
            }
            let kind = unsafe { (*ace.cast::<ACE_HEADER>()).AceType };
            if kind == 1 {
                continue;
            } // An access-denied ACE never broadens access.
            if kind != 0 {
                return Ok(false);
            }
            let trustee =
                unsafe { std::ptr::addr_of!((*ace.cast::<ACCESS_ALLOWED_ACE>()).SidStart) };
            let trustee = sid_text(trustee.cast_mut().cast())?;
            if trustee != user && trustee != "S-1-5-18" && trustee != "S-1-5-32-544" {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub fn information(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
        let mut info = unsafe { std::mem::zeroed() };
        unsafe {
            checked(GetFileInformationByHandle(file.as_raw_handle(), &mut info))?;
        }
        Ok(info)
    }

    pub fn reopen(file: &File) -> io::Result<File> {
        let handle = unsafe {
            ReOpenFile(
                file.as_raw_handle(),
                FILE_GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                0,
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_handle(handle) })
    }
}
