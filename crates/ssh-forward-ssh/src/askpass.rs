use std::{env, io, process::Command};

use crate::SshError;

const ASKPASS_CREDENTIAL: &str = "SSH_FORWARD_ASKPASS_CREDENTIAL";

pub(crate) fn configure(command: &mut Command, credential: Option<&str>) -> Result<(), SshError> {
    command.env_remove(ASKPASS_CREDENTIAL);
    command.env_remove("SSH_FORWARD_PASSWORD");
    command.env_remove("SSH_ASKPASS");
    command.env("SSH_ASKPASS_REQUIRE", "never");

    if let Some(credential) = credential {
        if !cfg!(windows) {
            return Err(SshError::Start(io::Error::new(
                io::ErrorKind::Unsupported,
                "password authentication is only supported on Windows",
            )));
        }
        command
            .env("SSH_ASKPASS", env::current_exe().map_err(SshError::Start)?)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env("DISPLAY", "ssh-forward")
            .env(ASKPASS_CREDENTIAL, credential);
    }
    Ok(())
}

pub(crate) fn dispatch() {
    #[cfg(windows)]
    if let Ok(credential) = env::var(ASKPASS_CREDENTIAL)
        && env::var("SSH_ASKPASS_REQUIRE").as_deref() == Ok("force")
        && env::args_os().len() == 2
    {
        if env::var_os("SSH_ASKPASS_PROMPT").is_some() {
            std::process::exit(1);
        }
        match write_password(&credential) {
            Ok(()) => std::process::exit(0),
            Err(error) => {
                eprintln!("SSH askpass: {error}");
                std::process::exit(1);
            }
        }
    }
}

#[cfg(windows)]
fn write_password(credential: &str) -> io::Result<()> {
    use std::io::Write;

    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
        },
    };

    let mut encrypted = STANDARD.decode(credential).map_err(io::Error::other)?;
    let input = CRYPT_INTEGER_BLOB {
        cbData: encrypted.len().try_into().map_err(io::Error::other)?,
        pbData: encrypted.as_mut_ptr(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    let unlocked = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if unlocked == 0 {
        return Err(io::Error::other(
            "the credential could not be unlocked by this Windows user",
        ));
    }
    let result = if output.cbData == 0 {
        Ok(())
    } else {
        let password =
            unsafe { std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize) };
        let mut stdout = io::stdout().lock();
        let result = stdout.write_all(password).and_then(|()| stdout.flush());
        password.iter_mut().for_each(|byte| unsafe {
            std::ptr::write_volatile(byte, 0);
        });
        result
    };
    unsafe { LocalFree(output.pbData.cast()) };
    result
}
