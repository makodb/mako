// Copyright 2020 Tyler Neely
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
// http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.
//

use libc::{c_char, c_int, c_uchar, c_void, size_t};
use std::cmp::Ordering;
use std::ffi::CString;
use std::slice;

pub type CompareFn = dyn Fn(&[u8], &[u8]) -> Ordering;

pub type CompareTsFn = dyn Fn(&[u8], &[u8]) -> Ordering + Send + Sync;

pub type CompareWithoutTsFn = dyn Fn(&[u8], bool, &[u8], bool) -> Ordering + Send + Sync;

pub struct ComparatorCallback {
    pub name: CString,
    pub compare_fn: Box<CompareFn>,
}

impl ComparatorCallback {
    pub unsafe extern "C" fn destructor_callback(raw_cb: *mut c_void) {
        drop(unsafe { Box::from_raw(raw_cb as *mut Self) });
    }

    pub unsafe extern "C" fn name_callback(raw_cb: *mut c_void) -> *const c_char {
        let cb: &mut Self = unsafe { &mut *(raw_cb as *mut Self) };
        let ptr = cb.name.as_ptr();
        ptr as *const c_char
    }

    pub unsafe extern "C" fn compare_callback(
        raw_cb: *mut c_void,
        a_raw: *const c_char,
        a_len: size_t,
        b_raw: *const c_char,
        b_len: size_t,
    ) -> c_int {
        let cb: &mut Self = unsafe { &mut *(raw_cb as *mut Self) };
        let a: &[u8] = unsafe { slice::from_raw_parts(a_raw.cast::<u8>(), a_len) };
        let b: &[u8] = unsafe { slice::from_raw_parts(b_raw.cast::<u8>(), b_len) };
        (cb.compare_fn)(a, b) as c_int
    }
}

pub struct ComparatorWithTsCallback {
    pub name: CString,
    pub compare_fn: Box<CompareTsFn>,
    pub compare_ts_fn: Box<CompareTsFn>,
    pub compare_without_ts_fn: Box<CompareWithoutTsFn>,
}

// RocksDB permits a null data pointer for an empty Slice. Even an empty
// Rust slice constructed with from_raw_parts must have a non-null pointer.
unsafe fn comparator_slice<'a>(data: *const c_char, len: size_t) -> &'a [u8] {
    if len == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(data.cast::<u8>(), len) }
    }
}

impl ComparatorWithTsCallback {
    pub unsafe extern "C" fn destructor_callback(raw_cb: *mut c_void) {
        drop(unsafe { Box::from_raw(raw_cb as *mut Self) });
    }

    pub unsafe extern "C" fn name_callback(raw_cb: *mut c_void) -> *const c_char {
        // RocksDB may call these methods concurrently, including from compaction.
        let cb = unsafe { &*raw_cb.cast::<Self>() };
        let ptr = cb.name.as_ptr();
        ptr as *const c_char
    }

    pub unsafe extern "C" fn compare_callback(
        raw_cb: *mut c_void,
        a_raw: *const c_char,
        a_len: size_t,
        b_raw: *const c_char,
        b_len: size_t,
    ) -> c_int {
        let cb = unsafe { &*raw_cb.cast::<Self>() };
        let a = unsafe { comparator_slice(a_raw, a_len) };
        let b = unsafe { comparator_slice(b_raw, b_len) };
        (cb.compare_fn)(a, b) as c_int
    }

    pub unsafe extern "C" fn compare_ts_callback(
        raw_cb: *mut c_void,
        a_ts_raw: *const c_char,
        a_ts_len: size_t,
        b_ts_raw: *const c_char,
        b_ts_len: size_t,
    ) -> c_int {
        let cb = unsafe { &*raw_cb.cast::<Self>() };
        let a_ts = unsafe { comparator_slice(a_ts_raw, a_ts_len) };
        let b_ts = unsafe { comparator_slice(b_ts_raw, b_ts_len) };
        (cb.compare_ts_fn)(a_ts, b_ts) as c_int
    }

    pub unsafe extern "C" fn compare_without_ts_callback(
        raw_cb: *mut c_void,
        a_raw: *const c_char,
        a_len: size_t,
        a_has_ts_raw: c_uchar,
        b_raw: *const c_char,
        b_len: size_t,
        b_has_ts_raw: c_uchar,
    ) -> c_int {
        let cb = unsafe { &*raw_cb.cast::<Self>() };
        let a = unsafe { comparator_slice(a_raw, a_len) };
        let a_has_ts = a_has_ts_raw != 0;
        let b = unsafe { comparator_slice(b_raw, b_len) };
        let b_has_ts = b_has_ts_raw != 0;
        (cb.compare_without_ts_fn)(a, a_has_ts, b, b_has_ts) as c_int
    }
}
