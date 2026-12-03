//! What the gio crate does not wrap: GDesktopAppInfo (GLib 2.86 moved it to
//! GioUnix, which gio-rs 0.22 leaves out; the functions are libgio's, as
//! they were), and TinySPARQL, LocalSearch's client library, which the
//! original imported only when it first searched files (a missing one only
//! turned file search off). That one is opened at run time for the same
//! reason, with the same calls the original made through Tsparql.

use gtk::gio;
use gtk::glib::{self, translate::*};
use std::ffi::{c_char, c_int, c_void, CStr, CString};

#[link(name = "gio-2.0")]
unsafe extern "C" {
    fn g_desktop_app_info_search(search_string: *const c_char) -> *mut *mut *mut c_char;
    fn g_desktop_app_info_new(desktop_id: *const c_char) -> *mut gio::ffi::GAppInfo;
    fn g_desktop_app_info_get_generic_name(info: *mut gio::ffi::GAppInfo) -> *const c_char;
}

/// Gio.DesktopAppInfo.search(query): the app IDs in groups, best first.
pub fn app_search(query: &str) -> Vec<Vec<String>> {
    let Ok(q) = CString::new(query) else { return Vec::new() };
    let mut out = Vec::new();
    unsafe {
        let groups = g_desktop_app_info_search(q.as_ptr());
        if groups.is_null() {
            return out;
        }
        let mut i = 0;
        while !(*groups.add(i)).is_null() {
            let g = *groups.add(i);
            let mut j = 0;
            let mut ids = Vec::new();
            while !(*g.add(j)).is_null() {
                ids.push(CStr::from_ptr(*g.add(j)).to_string_lossy().into_owned());
                j += 1;
            }
            out.push(ids);
            glib::ffi::g_strfreev(g);
            i += 1;
        }
        glib::ffi::g_free(groups as *mut c_void);
    }
    out
}

/// Gio.DesktopAppInfo.new(id), as the AppInfo it is.
pub fn app_info(id: &str) -> Option<gio::AppInfo> {
    let id = CString::new(id).ok()?;
    let p = unsafe { g_desktop_app_info_new(id.as_ptr()) };
    if p.is_null() {
        return None;
    }
    Some(unsafe { from_glib_full(p) })
}

/// DesktopAppInfo.get_generic_name()
pub fn generic_name(a: &gio::AppInfo) -> Option<String> {
    let p = unsafe { g_desktop_app_info_get_generic_name(a.to_glib_none().0) };
    if p.is_null() {
        return None;
    }
    Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
}

/// str() of a GLib.Error as PyGObject gives it: "domain: message (code)".
pub fn gerror_text(e: &glib::Error) -> String {
    let p: *const glib::ffi::GError = e.to_glib_none().0;
    let code = unsafe { (*p).code };
    format!("{}: {} ({code})", e.domain().as_str(), e.message())
}

type GErr = *mut *mut glib::ffi::GError;
type BusNew = unsafe extern "C" fn(*const c_char, *const c_char, *mut c_void, GErr) -> *mut c_void;
type QueryStatement = unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_void, GErr) -> *mut c_void;
type BindString = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char);
type ExecuteAsync = unsafe extern "C" fn(*mut c_void, *mut c_void, gio::ffi::GAsyncReadyCallback, *mut c_void);
type ExecuteFinish = unsafe extern "C" fn(*mut c_void, *mut gio::ffi::GAsyncResult, GErr) -> *mut c_void;
type CursorNext = unsafe extern "C" fn(*mut c_void, *mut c_void, GErr) -> c_int;
type CursorGetString = unsafe extern "C" fn(*mut c_void, c_int, *mut libc::c_long) -> *const c_char;
type CursorGetDouble = unsafe extern "C" fn(*mut c_void, c_int) -> f64;
type CursorClose = unsafe extern "C" fn(*mut c_void);

/// The library's functions the original called.
pub struct Sparql {
    bus_new: BusNew,
    query_statement: QueryStatement,
    bind_string: BindString,
    execute_async: ExecuteAsync,
    execute_finish: ExecuteFinish,
    cursor_next: CursorNext,
    cursor_get_string: CursorGetString,
    cursor_get_double: CursorGetDouble,
    cursor_close: CursorClose,
}

unsafe fn sym<T: Copy>(h: *mut c_void, name: &CStr) -> Option<T> {
    let p = unsafe { libc::dlsym(h, name.as_ptr()) };
    (!p.is_null()).then(|| unsafe { std::mem::transmute_copy(&p) })
}

impl Sparql {
    /// The library, or the words the original's import failed with.
    pub fn open() -> Result<Sparql, String> {
        let h = unsafe { libc::dlopen(c"libtinysparql-3.0.so.0".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if h.is_null() {
            return Err("Namespace Tsparql not available".into());
        }
        let all = || unsafe {
            Some(Sparql {
                bus_new: sym(h, c"tracker_sparql_connection_bus_new")?,
                query_statement: sym(h, c"tracker_sparql_connection_query_statement")?,
                bind_string: sym(h, c"tracker_sparql_statement_bind_string")?,
                execute_async: sym(h, c"tracker_sparql_statement_execute_async")?,
                execute_finish: sym(h, c"tracker_sparql_statement_execute_finish")?,
                cursor_next: sym(h, c"tracker_sparql_cursor_next")?,
                cursor_get_string: sym(h, c"tracker_sparql_cursor_get_string")?,
                cursor_get_double: sym(h, c"tracker_sparql_cursor_get_double")?,
                cursor_close: sym(h, c"tracker_sparql_cursor_close")?,
            })
        };
        all().ok_or_else(|| "Namespace Tsparql not available".to_string())
    }

    /// SparqlConnection.bus_new(service, None, None).query_statement(query,
    /// None): the prepared search, kept for the window's life.
    pub fn statement(&'static self, service: &str, query: &str) -> Result<Statement, glib::Error> {
        let service = CString::new(service).unwrap_or_default();
        let query = CString::new(query).unwrap_or_default();
        let mut err: *mut glib::ffi::GError = std::ptr::null_mut();
        unsafe {
            let conn = (self.bus_new)(service.as_ptr(), std::ptr::null(), std::ptr::null_mut(), &mut err);
            if conn.is_null() {
                return Err(from_glib_full(err));
            }
            let stmt = (self.query_statement)(conn, query.as_ptr(), std::ptr::null_mut(), &mut err);
            if stmt.is_null() {
                gobject_unref(conn);
                return Err(from_glib_full(err));
            }
            // the statement holds the connection
            gobject_unref(conn);
            Ok(Statement { lib: self, ptr: stmt })
        }
    }
}

unsafe fn gobject_unref(p: *mut c_void) {
    unsafe { glib::gobject_ffi::g_object_unref(p as *mut glib::gobject_ffi::GObject) }
}

pub struct Statement {
    lib: &'static Sparql,
    ptr: *mut c_void,
}

/// One row of the index's answer: (url, rank, modified).
pub type Row = (Option<String>, f64, Option<String>);

impl Statement {
    pub fn bind_string(&self, name: &str, value: &str) {
        let (n, v) = (CString::new(name).unwrap_or_default(), CString::new(value).unwrap_or_default());
        unsafe { (self.lib.bind_string)(self.ptr, n.as_ptr(), v.as_ptr()) }
    }

    /// execute_async(cancel, done); done gets the rows read with
    /// cursor.next(cancel) on the main thread, as the original read them,
    /// or the error that stopped it.
    pub fn execute_async(&self, cancel: &gio::Cancellable, done: Box<dyn FnOnce(Result<Vec<Row>, glib::Error>)>) {
        struct Pending {
            lib: &'static Sparql,
            stmt: *mut c_void,
            cancel: gio::Cancellable,
            done: Box<dyn FnOnce(Result<Vec<Row>, glib::Error>)>,
        }
        unsafe extern "C" fn ready(_src: *mut glib::gobject_ffi::GObject, res: *mut gio::ffi::GAsyncResult, data: *mut c_void) {
            let p: Box<Pending> = unsafe { Box::from_raw(data as *mut Pending) };
            let cancel_ptr: *mut gio::ffi::GCancellable = p.cancel.to_glib_none().0;
            let cancel_ptr = cancel_ptr as *mut c_void;
            let mut err: *mut glib::ffi::GError = std::ptr::null_mut();
            let mut read = || -> Result<Vec<Row>, glib::Error> {
                unsafe {
                    let cur = (p.lib.execute_finish)(p.stmt, res, &mut err);
                    if cur.is_null() {
                        return Err(from_glib_full(err));
                    }
                    let mut rows = Vec::new();
                    let text = |col: c_int| {
                        let s = (p.lib.cursor_get_string)(cur, col, std::ptr::null_mut());
                        (!s.is_null()).then(|| CStr::from_ptr(s).to_string_lossy().into_owned())
                    };
                    loop {
                        let mut e2: *mut glib::ffi::GError = std::ptr::null_mut();
                        let more = (p.lib.cursor_next)(cur, cancel_ptr, &mut e2);
                        if !e2.is_null() {
                            gobject_unref(cur);
                            return Err(from_glib_full(e2));
                        }
                        if more == 0 {
                            break;
                        }
                        rows.push((text(0), (p.lib.cursor_get_double)(cur, 1), text(2)));
                    }
                    (p.lib.cursor_close)(cur);
                    gobject_unref(cur);
                    Ok(rows)
                }
            };
            let got = read();
            let Pending { done, stmt, .. } = *p;
            unsafe { gobject_unref(stmt) };
            done(got);
        }
        unsafe {
            glib::gobject_ffi::g_object_ref(self.ptr as *mut glib::gobject_ffi::GObject);
        }
        let pending = Box::new(Pending { lib: self.lib, stmt: self.ptr, cancel: cancel.clone(), done });
        unsafe {
            (self.lib.execute_async)(
                self.ptr,
                ToGlibPtr::<*mut gio::ffi::GCancellable>::to_glib_none(cancel).0 as *mut c_void,
                Some(ready),
                Box::into_raw(pending) as *mut c_void,
            )
        }
    }
}
