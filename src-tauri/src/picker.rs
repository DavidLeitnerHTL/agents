use std::path::PathBuf;

#[cfg(windows)]
pub(crate) fn owner(window: &tauri::WebviewWindow) -> Result<isize, String> {
    Ok(window.hwnd().map_err(|error| error.to_string())?.0 as isize)
}

#[cfg(not(windows))]
pub(crate) fn owner(_: &tauri::WebviewWindow) -> Result<isize, String> {
    Err("Native file dialogs are available on Windows.".into())
}

pub(crate) async fn browse(
    window: tauri::WebviewWindow,
    folder: Option<String>,
) -> Result<Option<String>, String> {
    let owner = owner(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        choose(owner, Dialog::Folder(folder))
            .map(|path| path.map(|path| path.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|error| error.to_string())?
}

pub(crate) fn save(
    owner: isize,
    filename: &str,
    extension: &str,
) -> Result<Option<PathBuf>, String> {
    choose(
        owner,
        Dialog::Save {
            filename,
            extension,
        },
    )
}

enum Dialog<'a> {
    Folder(Option<String>),
    Save {
        filename: &'a str,
        extension: &'a str,
    },
}

#[cfg(windows)]
fn choose(owner: isize, kind: Dialog<'_>) -> Result<Option<PathBuf>, String> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::core::{w, HRESULT, HSTRING, PCWSTR};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FileOpenDialog, FileSaveDialog, IFileDialog, IShellItem, SHCreateItemFromParsingName,
        FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST,
        FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
    };

    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    let open = || -> windows::core::Result<Option<PathBuf>> {
        // The blocking thread owns the COM apartment and all dialog interfaces.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let _apartment = Apartment;
            let class = match &kind {
                Dialog::Folder(_) => &FileOpenDialog,
                Dialog::Save { .. } => &FileSaveDialog,
            };
            let dialog: IFileDialog = CoCreateInstance(class, None, CLSCTX_INPROC_SERVER)?;
            let options =
                dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR;
            match kind {
                Dialog::Folder(folder) => {
                    dialog.SetOptions(options | FOS_PICKFOLDERS)?;
                    dialog.SetTitle(w!("Choose a project folder"))?;
                    if let Some(folder) = folder.filter(|value| !value.contains('\0')) {
                        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(
                            &HSTRING::from(folder),
                            None,
                        ) {
                            let _ = dialog.SetFolder(&item);
                        }
                    }
                }
                Dialog::Save {
                    filename,
                    extension,
                } => {
                    dialog.SetOptions(options | FOS_OVERWRITEPROMPT)?;
                    dialog.SetTitle(w!("Export token usage"))?;
                    let label = HSTRING::from(format!("{} file", extension.to_ascii_uppercase()));
                    let pattern = HSTRING::from(format!("*.{extension}"));
                    dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
                        pszName: PCWSTR(label.as_ptr()),
                        pszSpec: PCWSTR(pattern.as_ptr()),
                    }])?;
                    dialog.SetDefaultExtension(&HSTRING::from(extension))?;
                    dialog.SetFileName(&HSTRING::from(filename))?;
                }
            }
            match dialog.Show(Some(HWND(owner as _))) {
                Err(error) if error.code() == HRESULT(0x8007_04C7u32 as i32) => return Ok(None),
                result => result?,
            }
            let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let result = PathBuf::from(OsString::from_wide(path.as_wide()));
            CoTaskMemFree(Some(path.0.cast()));
            Ok(Some(result))
        }
    };
    open().map_err(|error| format!("Could not open the file dialog. {error}"))
}

#[cfg(not(windows))]
fn choose(_: isize, _: Dialog<'_>) -> Result<Option<PathBuf>, String> {
    Err("Native file dialogs are available on Windows.".into())
}
