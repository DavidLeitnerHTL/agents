#[cfg(windows)]
pub(super) async fn browse(
    window: tauri::WebviewWindow,
    folder: Option<String>,
) -> Result<Option<String>, String> {
    let owner = window.hwnd().map_err(|e| e.to_string())?.0 as isize;
    super::blocking(move || {
        choose(owner, folder).map_err(|e| format!("Could not open the folder picker: {e}"))
    })
    .await
}

#[cfg(windows)]
fn choose(owner: isize, folder: Option<String>) -> windows::core::Result<Option<String>> {
    use windows::core::{w, HRESULT, PCWSTR};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName,
        FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
    };
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    // The blocking thread owns the COM apartment and all dialog interfaces.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _apartment = Apartment;
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(
            dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST,
        )?;
        dialog.SetTitle(w!("Choose a project folder"))?;
        if let Some(folder) = folder.filter(|value| !value.contains('\0')) {
            let wide: Vec<u16> = folder.encode_utf16().chain([0]).collect();
            if let Ok(item) =
                SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None)
            {
                let _ = dialog.SetFolder(&item);
            }
        }
        match dialog.Show(Some(HWND(owner as _))) {
            Err(error) if error.code() == HRESULT(0x8007_04C7u32 as i32) => return Ok(None),
            result => result?,
        }
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let result = path.to_string();
        CoTaskMemFree(Some(path.0.cast()));
        Ok(Some(result?))
    }
}

#[cfg(not(windows))]
pub(super) async fn browse(
    _: tauri::WebviewWindow,
    _: Option<String>,
) -> Result<Option<String>, String> {
    Err("The native folder picker is available on Windows.".into())
}
