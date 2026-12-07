//! The Open Folder dialog as VS Code shows it on Windows: titled "Open Folder", with a "&Select folder" button, starting
//! in a given folder. gpui's path prompt can set neither the title nor the start folder, so Windows gets its own dialog.
use gpui::{App, Window};
use std::future::Future;
use std::path::PathBuf;

/// Resolves to the chosen folder, or None when the dialog is cancelled.
#[cfg(windows)]
pub fn pick_folder(window: &Window, start: Option<PathBuf>, _cx: &mut App) -> impl Future<Output = Option<PathBuf>> + use<> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let owner = match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => Some(h.hwnd.get()),
        _ => None,
    };
    let (tx, rx) = async_channel::bounded(1);
    // The dialog runs its own modal loop; gpui keeps pumping the owner window's messages meanwhile.
    std::thread::spawn(move || {
        tx.send_blocking(win::show(owner, start).ok().flatten()).ok();
    });
    async move { rx.recv().await.ok().flatten() }
}

#[cfg(not(windows))]
pub fn pick_folder(_window: &Window, _start: Option<PathBuf>, cx: &mut App) -> impl Future<Output = Option<PathBuf>> + use<> {
    let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Select folder".into()) });
    async move { rx.await.ok()?.ok()??.into_iter().next() }
}

#[cfg(windows)]
mod win {
    use std::path::PathBuf;
    use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize};
    use windows::Win32::UI::Shell::{FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH};
    use windows::core::{HRESULT, HSTRING, Result};

    pub(super) fn show(owner: Option<isize>, start: Option<PathBuf>) -> Result<Option<PathBuf>> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let result = (|| {
                let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
                dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
                dialog.SetTitle(&HSTRING::from("Open Folder"))?;
                dialog.SetOkButtonLabel(&HSTRING::from("&Select folder"))?;
                // A start folder that no longer exists is skipped, and Windows picks its own.
                if let Some(item) = start.and_then(|dir| SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(dir.as_path()), None).ok()) {
                    dialog.SetFolder(&item)?;
                }
                match dialog.Show(owner.map(|h| HWND(h as *mut _))) {
                    Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => return Ok(None),
                    r => r?,
                }
                let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
                let path = name.to_string();
                CoTaskMemFree(Some(name.0 as *const _));
                Ok(path.ok().map(PathBuf::from))
            })();
            CoUninitialize();
            result
        }
    }
}
