pub mod bridge;

use bridge::{EngineHandle, SessionHandle};
use jni::JNIEnv;
use jni::objects::{JClass, JObject, JShortArray, JString};
use jni::sys::{jfloat, jint, jlong, jstring};
use std::panic::{self, AssertUnwindSafe};

fn throw_runtime(env: &mut JNIEnv, message: &str) {
    let _ = env.throw_new("java/lang/RuntimeException", message);
}

fn jstring_to_rust(env: &mut JNIEnv, s: &JString) -> Result<String, String> {
    if s.is_null() {
        return Ok(String::new());
    }
    env.get_string(s)
        .map(|js| js.into())
        .map_err(|e| format!("failed to read JNI string: {e}"))
}

fn rust_to_jstring(env: &mut JNIEnv, s: &str) -> jstring {
    match env.new_string(s) {
        Ok(js) => js.into_raw(),
        Err(e) => {
            throw_runtime(env, &format!("failed to allocate JNI string: {e}"));
            JObject::null().into_raw()
        }
    }
}

fn read_short_array_opt(
    env: &JNIEnv,
    arr: &JShortArray,
) -> Result<Option<Vec<i16>>, String> {
    if arr.is_null() {
        return Ok(None);
    }
    let len = env
        .get_array_length(arr)
        .map_err(|e| format!("failed to read ShortArray length: {e}"))?;
    if len <= 0 {
        return Ok(None);
    }
    let mut buf = vec![0i16; len as usize];
    env.get_short_array_region(arr, 0, &mut buf)
        .map_err(|e| format!("failed to copy ShortArray region: {e}"))?;
    Ok(Some(buf))
}

fn panic_payload_to_string(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        format!("native panic: {s}")
    } else if let Some(s) = payload.downcast_ref::<String>() {
        format!("native panic: {s}")
    } else {
        "native panic (unknown payload)".to_string()
    }
}

fn run_jni_jlong<F>(env: &mut JNIEnv, f: F) -> jlong
where
    F: FnOnce(&mut JNIEnv) -> Result<jlong, String>,
{
    match panic::catch_unwind(AssertUnwindSafe(|| f(env))) {
        Ok(Ok(v)) => v,
        Ok(Err(err)) => {
            throw_runtime(env, &err);
            0
        }
        Err(payload) => {
            throw_runtime(env, &panic_payload_to_string(payload));
            0
        }
    }
}

fn run_jni_jstring<F>(env: &mut JNIEnv, f: F) -> jstring
where
    F: FnOnce(&mut JNIEnv) -> Result<Option<String>, String>,
{
    match panic::catch_unwind(AssertUnwindSafe(|| f(env))) {
        Ok(Ok(Some(text))) => rust_to_jstring(env, &text),
        Ok(Ok(None)) => JObject::null().into_raw(),
        Ok(Err(err)) => {
            throw_runtime(env, &err);
            JObject::null().into_raw()
        }
        Err(payload) => {
            throw_runtime(env, &panic_payload_to_string(payload));
            JObject::null().into_raw()
        }
    }
}

fn run_jni_void<F>(env: &mut JNIEnv, f: F)
where
    F: FnOnce(&mut JNIEnv) -> Result<(), String>,
{
    match panic::catch_unwind(AssertUnwindSafe(|| f(env))) {
        Ok(Ok(())) => {}
        Ok(Err(err)) => throw_runtime(env, &err),
        Err(payload) => throw_runtime(env, &panic_payload_to_string(payload)),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_sudravirodhin_tinyquill_nativebridge_TinyQuillNative_nativeLoadModels(
    mut env: JNIEnv,
    _class: JClass,
    asr_path: JString,
    vad_path: JString,
    threads: jint,
) -> jlong {
    run_jni_jlong(&mut env, |env| {
        let asr = jstring_to_rust(env, &asr_path)?;
        let vad = jstring_to_rust(env, &vad_path)?;
        let engine = EngineHandle::load(&asr, &vad, threads)?;
        Ok(Box::into_raw(Box::new(engine)) as jlong)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_sudravirodhin_tinyquill_nativebridge_TinyQuillNative_nativeUnloadModels(
    mut env: JNIEnv,
    _class: JClass,
    engine_handle: jlong,
) {
    run_jni_void(&mut env, |_| {
        if engine_handle != 0 {
            // SAFETY: `engine_handle` was allocated via `Box::into_raw(Box::new(EngineHandle))`
            // in `nativeLoadModels` and is unloaded at most once by the Kotlin controller.
            unsafe {
                drop(Box::from_raw(engine_handle as *mut EngineHandle));
            }
        }
        Ok(())
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_sudravirodhin_tinyquill_nativebridge_TinyQuillNative_nativeSessionStart(
    mut env: JNIEnv,
    _class: JClass,
    engine_handle: jlong,
    dict_text: JString,
    hotword_score: jfloat,
    trailing_ellipsis: JString,
) -> jlong {
    run_jni_jlong(&mut env, |env| {
        if engine_handle == 0 {
            return Err("engineHandle is null (models not loaded)".to_string());
        }
        let dict = jstring_to_rust(env, &dict_text)?;
        let ellipsis = jstring_to_rust(env, &trailing_ellipsis)?;
        // SAFETY: `engine_handle` is a valid non-null pointer to a live `EngineHandle`.
        let engine = unsafe { &*(engine_handle as *const EngineHandle) };
        let session = SessionHandle::start(engine, &dict, hotword_score, &ellipsis)?;
        Ok(Box::into_raw(Box::new(session)) as jlong)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_sudravirodhin_tinyquill_nativebridge_TinyQuillNative_nativeSessionPushPcm16(
    mut env: JNIEnv,
    _class: JClass,
    session_handle: jlong,
    pcm16: JShortArray,
    len: jint,
) -> jstring {
    run_jni_jstring(&mut env, |env| {
        if session_handle == 0 || pcm16.is_null() || len <= 0 {
            return Ok(None);
        }
        let arr_len = env
            .get_array_length(&pcm16)
            .map_err(|e| format!("failed to read pcm16 array length: {e}"))?;
        let copy_len = (len.min(arr_len)).max(0) as usize;
        if copy_len == 0 {
            return Ok(None);
        }
        let mut buf = vec![0i16; copy_len];
        env.get_short_array_region(&pcm16, 0, &mut buf)
            .map_err(|e| format!("failed to copy pcm16 samples: {e}"))?;
        // SAFETY: `session_handle` is a valid non-null pointer to a live `SessionHandle`
        // accessed sequentially by the Kotlin audio pipeline.
        let session = unsafe { &mut *(session_handle as *mut SessionHandle) };
        Ok(session.push_pcm16(&buf))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_sudravirodhin_tinyquill_nativebridge_TinyQuillNative_nativeSessionFinish(
    mut env: JNIEnv,
    _class: JClass,
    session_handle: jlong,
) -> jstring {
    run_jni_jstring(&mut env, |_| {
        if session_handle == 0 {
            return Err("sessionHandle is null".to_string());
        }
        // SAFETY: `session_handle` was allocated via `Box::into_raw` in `nativeSessionStart`
        // and is consumed exactly once by either `nativeSessionFinish` or `nativeSessionCancel`.
        let session = unsafe { Box::from_raw(session_handle as *mut SessionHandle) };
        let dto = session.finish();
        let json = serde_json::to_string(&dto)
            .map_err(|e| format!("failed to serialize session finish result: {e}"))?;
        Ok(Some(json))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_sudravirodhin_tinyquill_nativebridge_TinyQuillNative_nativeSessionCancel(
    mut env: JNIEnv,
    _class: JClass,
    session_handle: jlong,
) {
    run_jni_void(&mut env, |_| {
        if session_handle != 0 {
            // SAFETY: `session_handle` was allocated via `Box::into_raw` in `nativeSessionStart`
            // and is consumed exactly once.
            unsafe {
                drop(Box::from_raw(session_handle as *mut SessionHandle));
            }
        }
        Ok(())
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_sudravirodhin_tinyquill_nativebridge_TinyQuillNative_nativeValidateDictionary(
    mut env: JNIEnv,
    _class: JClass,
    dict_text: JString,
) -> jstring {
    run_jni_jstring(&mut env, |env| {
        let dict = jstring_to_rust(env, &dict_text)?;
        bridge::validate_dictionary(&dict).map(Some)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_sudravirodhin_tinyquill_nativebridge_TinyQuillNative_nativeTeachEvaluate(
    mut env: JNIEnv,
    _class: JClass,
    engine_handle: jlong,
    target_word: JString,
    dict_text: JString,
    hotword_score: jfloat,
    take1_pcm16: JShortArray,
    take2_pcm16: JShortArray,
    take3_pcm16: JShortArray,
) -> jstring {
    run_jni_jstring(&mut env, |env| {
        if engine_handle == 0 {
            return Err("engineHandle is null (models not loaded)".to_string());
        }
        let target = jstring_to_rust(env, &target_word)?;
        let dict = jstring_to_rust(env, &dict_text)?;
        let t1 = read_short_array_opt(env, &take1_pcm16)?;
        let t2 = read_short_array_opt(env, &take2_pcm16)?;
        let t3 = read_short_array_opt(env, &take3_pcm16)?;
        let takes: [Option<&[i16]>; 3] = [t1.as_deref(), t2.as_deref(), t3.as_deref()];
        // SAFETY: `engine_handle` is a valid non-null pointer to a live `EngineHandle`.
        let engine = unsafe { &*(engine_handle as *const EngineHandle) };
        bridge::teach_evaluate(engine, &target, &dict, hotword_score, &takes).map(Some)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_sudravirodhin_tinyquill_nativebridge_TinyQuillNative_nativeHistoryAppend(
    mut env: JNIEnv,
    _class: JClass,
    history_path: JString,
    text: JString,
    duration_ms: jlong,
) -> jstring {
    run_jni_jstring(&mut env, |env| {
        let path = jstring_to_rust(env, &history_path)?;
        let body = jstring_to_rust(env, &text)?;
        bridge::history_append(&path, &body, duration_ms).map(Some)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_sudravirodhin_tinyquill_nativebridge_TinyQuillNative_nativeHistoryList(
    mut env: JNIEnv,
    _class: JClass,
    history_path: JString,
    limit: jint,
) -> jstring {
    run_jni_jstring(&mut env, |env| {
        let path = jstring_to_rust(env, &history_path)?;
        bridge::history_list(&path, limit).map(Some)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_sudravirodhin_tinyquill_nativebridge_TinyQuillNative_nativeScanSuggestions(
    mut env: JNIEnv,
    _class: JClass,
    history_path: JString,
    dict_text: JString,
) -> jstring {
    run_jni_jstring(&mut env, |env| {
        let path = jstring_to_rust(env, &history_path)?;
        let dict = jstring_to_rust(env, &dict_text)?;
        bridge::scan_suggestions(&path, &dict).map(Some)
    })
}
