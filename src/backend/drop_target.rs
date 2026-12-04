use crate::backend::click_through::ClickThroughManager;
use crate::events::{HwndHandle, UiEvent, UiSender};
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::{implement, BOOL, PCWSTR, Ref, Result, HRESULT};
use windows::Win32::Foundation::{
    DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, HWND, POINTL, S_OK,
};
use windows::Win32::System::Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
use windows::Win32::System::Ole::{
    DoDragDrop, IDropSource, IDropSource_Impl, IDropTarget, IDropTarget_Impl, RegisterDragDrop,
    ReleaseStgMedium, CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    DragQueryFileW, ILCreateFromPathW, ILFree, IShellFolder, SHBindToParent, HDROP,
};

static SELF_DRAGGING: AtomicBool = AtomicBool::new(false);

pub fn is_self_dragging() -> bool {
    SELF_DRAGGING.load(Ordering::SeqCst)
}

pub fn set_self_dragging(active: bool) {
    SELF_DRAGGING.store(active, Ordering::SeqCst);
}

#[implement(IDropSource)]
struct FileDropSource;

impl IDropSource_Impl for FileDropSource_Impl {
    fn QueryContinueDrag(
        &self,
        fescapepressed: BOOL,
        grfkeystate: MODIFIERKEYS_FLAGS,
    ) -> HRESULT {
        if fescapepressed.as_bool() {
            DRAGDROP_S_CANCEL
        } else if (grfkeystate & MK_LBUTTON).0 == 0 {
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }

    fn GiveFeedback(&self, _dweffect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

struct PidlGuard(*mut ITEMIDLIST);

impl Drop for PidlGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                ILFree(Some(self.0));
            }
        }
    }
}

/// Start a native Windows OLE file drag-out operation (`COPY | LINK`, never `MOVE`)
/// so Shelf files can be dropped into browser upload inputs, Explorer, WhatsApp, etc.
pub fn start_file_drag_out(path: &str) -> bool {
    let p = std::path::Path::new(path);
    if !p.exists() {
        return false;
    }
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let pidl = ILCreateFromPathW(PCWSTR(wide.as_ptr()));
        if pidl.is_null() {
            return false;
        }
        let _guard = PidlGuard(pidl);
        let mut child_pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        let Ok(parent): Result<IShellFolder> = SHBindToParent(pidl, Some(&mut child_pidl)) else {
            return false;
        };
        if child_pidl.is_null() {
            return false;
        }
        let children = [child_pidl as *const ITEMIDLIST];
        let Ok(data_obj): Result<IDataObject> =
            parent.GetUIObjectOf(HWND::default(), &children, None)
        else {
            return false;
        };
        let drop_source: IDropSource = FileDropSource.into();
        let mut effect = DROPEFFECT_NONE;
        let hr = DoDragDrop(
            &data_obj,
            &drop_source,
            DROPEFFECT_COPY | DROPEFFECT_LINK,
            &mut effect,
        );
        hr == DRAGDROP_S_DROP || hr == S_OK
    }
}

#[implement(IDropTarget)]
struct NotchDropTarget {
    hwnd: HwndHandle,
    ui: UiSender,
    click_through: ClickThroughManager,
}

impl NotchDropTarget {
    fn has_hdrop(pdataobj: &Option<&IDataObject>) -> bool {
        let Some(obj) = pdataobj else { return false };
        let fmt = FORMATETC {
            cfFormat: CF_HDROP.0,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        unsafe { obj.QueryGetData(&fmt).is_ok() }
    }

    fn extract_paths(pdataobj: &Option<&IDataObject>) -> Vec<String> {
        let Some(obj) = pdataobj else { return Vec::new() };
        let fmt = FORMATETC {
            cfFormat: CF_HDROP.0,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        unsafe {
            let Ok(mut stg) = obj.GetData(&fmt) else {
                return Vec::new();
            };
            let hdrop = HDROP(stg.u.hGlobal.0);
            let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
            let mut paths = Vec::with_capacity(count as usize);
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, None);
                if len > 0 {
                    let mut buf = vec![0u16; len as usize + 1];
                    let copied = DragQueryFileW(hdrop, i, Some(&mut buf));
                    if copied > 0 {
                        paths.push(String::from_utf16_lossy(&buf[..copied as usize]));
                    }
                }
            }
            ReleaseStgMedium(&mut stg);
            paths
        }
    }
}

impl IDropTarget_Impl for NotchDropTarget_Impl {
    fn DragEnter(
        &self,
        pdataobj: Ref<'_, IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> Result<()> {
        if is_self_dragging() {
            if !pdweffect.is_null() {
                unsafe {
                    *pdweffect = DROPEFFECT_NONE;
                }
            }
            return Ok(());
        }
        let obj = pdataobj.as_ref();
        let ok = NotchDropTarget::has_hdrop(&obj);
        if !pdweffect.is_null() {
            unsafe {
                *pdweffect = if ok { DROPEFFECT_COPY } else { DROPEFFECT_NONE };
            }
        }
        if ok {
            self.click_through.set_drag_active(self.hwnd, true);
            self.ui.send(UiEvent::FilesDragEnter);
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> Result<()> {
        if !pdweffect.is_null() {
            unsafe {
                *pdweffect = if is_self_dragging() {
                    DROPEFFECT_NONE
                } else {
                    DROPEFFECT_COPY
                };
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        if is_self_dragging() {
            return Ok(());
        }
        self.click_through.set_drag_active(self.hwnd, false);
        self.ui.send(UiEvent::FilesDragLeave);
        Ok(())
    }

    fn Drop(
        &self,
        pdataobj: Ref<'_, IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> Result<()> {
        if is_self_dragging() {
            if !pdweffect.is_null() {
                unsafe {
                    *pdweffect = DROPEFFECT_NONE;
                }
            }
            return Ok(());
        }
        let obj = pdataobj.as_ref();
        let paths = NotchDropTarget::extract_paths(&obj);
        if !pdweffect.is_null() {
            unsafe {
                *pdweffect = if paths.is_empty() {
                    DROPEFFECT_NONE
                } else {
                    DROPEFFECT_COPY
                };
            }
        }
        self.click_through.set_drag_active(self.hwnd, false);
        if !paths.is_empty() {
            self.ui.send(UiEvent::ShelfDropped(paths));
        } else {
            self.ui.send(UiEvent::FilesDragLeave);
        }
        Ok(())
    }
}

pub fn register_drop_target(
    hwnd: HwndHandle,
    ui: UiSender,
    click_through: ClickThroughManager,
) -> Option<IDropTarget> {
    if !hwnd.is_valid() {
        return None;
    }
    let target: IDropTarget = NotchDropTarget {
        hwnd,
        ui,
        click_through,
    }
    .into();
    unsafe {
        if RegisterDragDrop(HWND(hwnd.0 as *mut _), &target).is_ok() {
            Some(target)
        } else {
            None
        }
    }
}
