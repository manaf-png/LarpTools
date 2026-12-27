//! The only module that talks to raw Windows APIs, and the only one with `unsafe`.
#![allow(unsafe_code)]

use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::Child;

use windows::Foundation::Metadata::ApiInformation;
use windows::Globalization::Language;
use windows::Graphics::Imaging::BitmapDecoder;
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::UI::ViewManagement::AccessibilitySettings;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IDataObject};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    TerminateJobObject,
};
use windows::Win32::System::Ole::{DROPEFFECT_COPY, OleInitialize};
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemDirectoryW};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_DataObject, FOLDERID_Downloads, ILCreateFromPathW, ITaskbarList3, KF_FLAG_DEFAULT,
    SHCreateShellItemArrayFromIDLists, SHDoDragDrop, SHGetKnownFolderPath, SHOpenFolderAndSelectItems,
    SetCurrentProcessExplicitAppUserModelID, ShellExecuteW, TBPF_NOPROGRESS, TBPF_NORMAL, TaskbarList,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{BOOL, HSTRING, PCWSTR};

pub use windows::core::Error as WinError;
type Result<T> = std::result::Result<T, WinError>;

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

/// Call it first. Libraries loaded by name come from System32 only, not from the folder of the exe or
/// the current folder. Bundled programs also look in the current folder, so that becomes System32 too.
pub fn lock_search_paths() -> Result<()> {
    windows::core::link!("kernel32.dll" "system" fn SetDefaultDllDirectories(flags: u32) -> BOOL);
    const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x800;
    // SAFETY: takes one flag and no pointers.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32).ok()? };
    let mut dir = [0; 260];
    // SAFETY: the buffer is passed with its length.
    let len = unsafe { GetSystemDirectoryW(Some(&mut dir)) } as usize;
    std::env::set_current_dir(OsString::from_wide(&dir[..len.min(dir.len())]))?;
    Ok(())
}

/// A job object that kills every process in it when dropped, crash included.
pub struct ProcessTree(HANDLE);

// SAFETY: job object handles are process-wide and the APIs used on them are thread-safe.
unsafe impl Send for ProcessTree {}
// SAFETY: as above.
unsafe impl Sync for ProcessTree {}

impl ProcessTree {
    pub fn new(child: &Child) -> Result<Self> {
        // SAFETY: no pointers are passed; the returned handle is owned by `tree`.
        let tree = Self(unsafe { CreateJobObjectW(None, PCWSTR::null())? });
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: `info` is a live struct of the type and size this class expects.
        unsafe {
            SetInformationJobObject(
                tree.0,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size_of_val(&info) as u32,
            )?;
        }
        // SAFETY: both handles are valid for the duration of the call.
        unsafe { AssignProcessToJobObject(tree.0, HANDLE(child.as_raw_handle()))? };
        Ok(tree)
    }

    pub fn kill(&self) {
        // SAFETY: the handle is valid until drop. Failure means the tree is already gone.
        let _ = unsafe { TerminateJobObject(self.0, 1) };
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        // SAFETY: this struct owns the handle and closes it exactly once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Bytes the current user can still write in the folder's drive.
pub fn free_space(dir: &Path) -> Option<u64> {
    let dir = wide(dir.as_os_str());
    let mut free = 0u64;
    // SAFETY: `dir` is null-terminated and `free` outlives the call.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(dir.as_ptr()), Some(&mut free), None, None).ok()? };
    Some(free)
}

/// Keeps the PC awake while it lives. Must be dropped on the thread that made it.
pub struct KeepAwake(std::marker::PhantomData<*const ()>);

impl KeepAwake {
    pub fn new() -> Self {
        // SAFETY: only sets flags for the calling thread.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
        Self(std::marker::PhantomData)
    }
}

impl Default for KeepAwake {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        // SAFETY: only clears flags for the calling thread.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }
}

/// Shell item ids for some paths, freed on drop.
struct IdLists(Vec<*const ITEMIDLIST>);

impl IdLists {
    fn new(paths: &[PathBuf]) -> Self {
        let ids = paths.iter().filter_map(|p| {
            let mut p = wide(p.as_os_str());
            // The shell only knows backslashes.
            p.iter_mut().filter(|c| **c == u16::from(b'/')).for_each(|c| *c = u16::from(b'\\'));
            // SAFETY: `p` is null-terminated. Null means the path does not exist.
            let id = unsafe { ILCreateFromPathW(PCWSTR(p.as_ptr())) };
            (!id.is_null()).then_some(id.cast_const())
        });
        Self(ids.collect())
    }
}

impl Drop for IdLists {
    fn drop(&mut self) {
        for id in &self.0 {
            // SAFETY: ILCreateFromPathW allocates with the COM task allocator; freed once.
            unsafe { CoTaskMemFree(Some(id.cast())) };
        }
    }
}

/// The OLE object Explorer itself would offer for these files.
pub fn file_data_object(paths: &[PathBuf]) -> Result<IDataObject> {
    let ids = IdLists::new(paths);
    // SAFETY: COM is initialised by the caller's thread and the ids are alive.
    unsafe { SHCreateShellItemArrayFromIDLists(&ids.0)?.BindToHandler(None, &BHID_DataObject) }
}

/// Runs a drag of these files out of the window. Returns when the user lets go.
/// Call it on the interface thread with the mouse button down.
pub fn drag_files_out(hwnd: isize, paths: &[PathBuf]) -> Result<()> {
    init_ole()?;
    let data = file_data_object(paths)?;
    let hwnd = HWND(hwnd as *mut _);
    // SAFETY: OLE is initialised on this thread and the window belongs to it.
    unsafe { SHDoDragDrop(Some(hwnd), &data, None, DROPEFFECT_COPY)? };
    Ok(())
}

/// Safe to call more than once on a thread.
pub fn init_ole() -> Result<()> {
    // SAFETY: the reserved pointer is null. Never uninitialised: the thread is the UI thread.
    unsafe { OleInitialize(None) }
}

pub fn show_in_folder(path: &Path) -> Result<()> {
    init_ole()?;
    let ids = IdLists::new(&[path.to_path_buf()]);
    let Some(id) = ids.0.first() else {
        return Err(WinError::from_hresult(windows::Win32::Foundation::E_INVALIDARG));
    };
    // SAFETY: the id is alive; with no children the item itself is selected in its folder.
    unsafe { SHOpenFolderAndSelectItems(*id, None, 0) }
}

/// Opens a file, folder or `ms-settings:` link with its default app.
pub fn open(target: &OsStr) -> bool {
    let target = wide(target);
    // SAFETY: the string is null-terminated and outlives the call.
    let code = unsafe {
        ShellExecuteW(
            None,
            PCWSTR::null(),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    code.0 as isize > 32
}

thread_local! {
    static TASKBAR: RefCell<Option<ITaskbarList3>> = const { RefCell::new(None) };
}

/// Shows progress (0..=1) on the taskbar button, or clears it. Interface thread only.
pub fn taskbar_progress(hwnd: isize, fraction: Option<f32>) {
    TASKBAR.with_borrow_mut(|slot| {
        let hwnd = HWND(hwnd as *mut _);
        if slot.is_none() {
            // SAFETY: COM is initialised on the interface thread by the window backend.
            *slot = unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER).ok() };
        }
        let Some(bar) = slot else { return };
        // SAFETY: the interface is used on the thread that created it.
        let _ = unsafe {
            match fraction {
                Some(f) => bar
                    .SetProgressState(hwnd, TBPF_NORMAL)
                    .and_then(|()| bar.SetProgressValue(hwnd, (f * 1000.0) as u64, 1000)),
                None => bar.SetProgressState(hwnd, TBPF_NOPROGRESS),
            }
        };
    });
}

/// Unpackaged apps need a registered id before Windows shows their notifications.
pub fn register_app_id(app_id: &str, name: &str) -> Result<()> {
    let key = HSTRING::from(format!("Software\\Classes\\AppUserModelId\\{app_id}"));
    let value = wide(OsStr::new(name));
    // SAFETY: both strings are null-terminated and the byte count covers `value`.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &key,
            windows::core::w!("DisplayName"),
            REG_SZ.0,
            Some(value.as_ptr().cast()),
            (value.len() * 2) as u32,
        )
        .ok()?;
        SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(app_id))
    }
}

pub fn notify(app_id: &str, title: &str, body: &str) -> Result<()> {
    let doc = ToastNotificationManager::GetTemplateContent(
        windows::UI::Notifications::ToastTemplateType::ToastText02,
    )?;
    let texts = doc.GetElementsByTagName(&HSTRING::from("text"))?;
    for (i, s) in [title, body].into_iter().enumerate() {
        let node = doc.CreateTextNode(&HSTRING::from(s))?;
        texts.Item(i as u32)?.AppendChild(&node)?;
    }
    let toast = ToastNotification::CreateToastNotification(&doc)?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id))?.Show(&toast)
}

/// Windows 11 22H2 and later can blur the desktop behind a window.
pub fn has_backdrop() -> bool {
    let contract = HSTRING::from("Windows.Foundation.UniversalApiContract");
    ApiInformation::IsApiContractPresentByMajor(&contract, 15).unwrap_or(false)
}

pub fn high_contrast() -> bool {
    AccessibilitySettings::new().and_then(|a| a.HighContrast()).unwrap_or(false)
}

/// Languages Windows can read text in, as (tag, display name).
pub fn ocr_languages() -> Vec<(String, String)> {
    let Ok(list) = OcrEngine::AvailableRecognizerLanguages() else { return Vec::new() };
    list.into_iter()
        .filter_map(|l| {
            Some((l.LanguageTag().ok()?.to_string_lossy(), l.DisplayName().ok()?.to_string_lossy()))
        })
        .collect()
}

/// Longest image side Windows OCR accepts.
pub fn ocr_max_side() -> u32 {
    OcrEngine::MaxImageDimension().unwrap_or(2600)
}

/// Reads text from an encoded PNG. An empty `language` uses the Windows profile languages.
pub fn ocr_png(png: &[u8], language: &str) -> Result<String> {
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream)?;
    writer.WriteBytes(png)?;
    writer.StoreAsync()?.join()?;
    writer.DetachStream()?;
    stream.Seek(0)?;
    let bitmap = BitmapDecoder::CreateAsync(&stream)?.join()?.GetSoftwareBitmapAsync()?.join()?;
    let engine = if language.is_empty() {
        OcrEngine::TryCreateFromUserProfileLanguages()?
    } else {
        OcrEngine::TryCreateFromLanguage(&Language::CreateLanguage(&HSTRING::from(language))?)?
    };
    let mut lines = Vec::new();
    for line in engine.RecognizeAsync(&bitmap)?.join()?.Lines()? {
        lines.push(line.Text()?.to_string_lossy());
    }
    Ok(lines.join("\r\n"))
}

/// The user's Downloads folder, wherever they moved it.
pub fn downloads_dir() -> Option<PathBuf> {
    // SAFETY: the returned string is null-terminated, owned by us, and freed once after copying.
    unsafe {
        let raw = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None).ok()?;
        let path = PathBuf::from(OsString::from_wide(raw.as_wide()));
        CoTaskMemFree(Some(raw.0.cast()));
        Some(path)
    }
}

/// Today in the PC's time zone, as YYYY-MM-DD.
pub fn local_date() -> String {
    // SAFETY: takes no arguments and returns a plain struct.
    let t = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay)
}

/// Drops files on a window the way Explorer does, minus the mouse. For checking the app itself.
#[cfg(debug_assertions)]
pub fn simulate_drop(hwnd: isize, paths: &[PathBuf]) -> Result<()> {
    use windows::Win32::Foundation::POINTL;
    use windows::Win32::System::Ole::IDropTarget;
    use windows::Win32::System::SystemServices::MK_LBUTTON;
    use windows::Win32::UI::WindowsAndMessaging::GetPropW;
    use windows::core::Interface;
    let data = file_data_object(paths)?;
    let mut effect = DROPEFFECT_COPY;
    // SAFETY: OLE keeps the registered drop target in this window property for the window's
    // life, and this runs on the window's own thread.
    unsafe {
        let raw = GetPropW(HWND(hwnd as *mut _), windows::core::w!("OleDropTargetInterface")).0;
        let target = IDropTarget::from_raw_borrowed(&raw)
            .ok_or(WinError::from_hresult(windows::Win32::Foundation::E_POINTER))?;
        let at = POINTL::default();
        target.DragEnter(&data, MK_LBUTTON, at, &mut effect)?;
        target.Drop(&data, MK_LBUTTON, at, &mut effect)
    }
}

/// How many of the app's notifications Windows is holding.
#[cfg(debug_assertions)]
pub fn notification_count(app_id: &str) -> Result<u32> {
    ToastNotificationManager::History()?.GetHistoryWithId(&HSTRING::from(app_id))?.Size()
}
