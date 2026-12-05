use anyhow::{Context, Result};
use std::{os::windows::ffi::OsStrExt, path::Path};
use windows::{
    Win32::{
        Foundation::{DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, S_OK},
        System::{
            Com::{IBindCtx, IDataObject},
            Ole::{
                DROPEFFECT, DROPEFFECT_COPY, DoDragDrop, IDropSource, IDropSource_Impl,
                OleInitialize, OleUninitialize,
            },
            SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS},
        },
        UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName},
    },
    core::{BOOL, HRESULT, PCWSTR, implement},
};

#[implement(IDropSource)]
struct FileDropSource;
impl IDropSource_Impl for FileDropSource_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() {
            DRAGDROP_S_CANCEL
        } else if !keys.contains(MK_LBUTTON) {
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }
    fn GiveFeedback(&self, _effect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

struct OleGuard;
impl OleGuard {
    fn new() -> Result<Self> {
        unsafe {
            OleInitialize(None)?;
        }
        Ok(Self)
    }
}
impl Drop for OleGuard {
    fn drop(&mut self) {
        unsafe {
            OleUninitialize();
        }
    }
}

fn data_object(path: &Path) -> Result<IDataObject> {
    // Shell parsing uses regular absolute paths, not Rust's extended-length canonical prefix.
    let path = std::path::absolute(path)?;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let item: IShellItem =
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None::<&IBindCtx>)
                .context("Create the file's Windows shell item")?;
        item.BindToHandler(None::<&IBindCtx>, &BHID_DataObject)
            .context("Create the Windows file drag payload")
    }
}

/// Starts a normal Windows file drag. The user, not the app, chooses the drop destination.
pub fn start(path: &Path) -> Result<()> {
    anyhow::ensure!(path.is_file(), "Save or export the clip before dragging it");
    let _ole = OleGuard::new()?;
    let data = data_object(path)?;
    let source: IDropSource = FileDropSource.into();
    let mut effect = DROPEFFECT(0);
    unsafe {
        DoDragDrop(&data, &source, DROPEFFECT_COPY, &mut effect).ok()?;
    }
    Ok(())
}

pub fn validate_file_payload(path: &Path) -> Result<()> {
    use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
    let _ole = OleGuard::new()?;
    let data = data_object(path)?;
    let format = FORMATETC {
        cfFormat: 15,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    unsafe {
        data.QueryGetData(&format).ok()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drag_source_cancels_on_escape_and_drops_on_mouse_release() {
        let source: IDropSource = FileDropSource.into();
        unsafe {
            assert_eq!(
                source.QueryContinueDrag(true, MODIFIERKEYS_FLAGS(0)),
                DRAGDROP_S_CANCEL
            );
            assert_eq!(
                source.QueryContinueDrag(false, MODIFIERKEYS_FLAGS(0)),
                DRAGDROP_S_DROP
            );
            assert_eq!(source.QueryContinueDrag(false, MK_LBUTTON), S_OK);
        }
    }
}
