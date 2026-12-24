// crates/arcanaglyph-core/src/audio.rs

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};
use tracing::info;

use crate::error::ArcanaError;
use crate::event::EngineEvent;
use crate::transcriber::Transcriber;

/// Возвращает user-friendly имя текущего default-микрофона.
///
/// На Linux с PipeWire (через wpctl) — `node.description` от @DEFAULT_AUDIO_SOURCE@.
/// Это даёт реальные имена ("Built-in Audio Аналоговый стерео", "Anker SoundCore
/// Headset") которые **меняются** при подключении/отключении наушников.
/// cpal на PipeWire всегда показывает только "default" — поэтому per-device
/// usage gain на cpal name не работает (один и тот же ключ для всех мик).
///
/// Fallback (если wpctl нет / не PipeWire / не Linux) — cpal `Device::name()`.
pub fn default_input_device_name() -> Option<String> {
    // Linux + wpctl: реальное имя через PipeWire
    #[cfg(target_os = "linux")]
    if let Some(name) = wpctl_default_source_description() {
        return Some(name);
    }
    // Fallback на cpal
    let host = cpal::default_host();
    host.default_input_device()
        .and_then(|d| d.description().ok().map(|desc| desc.name().to_string()))
}

/// Парсит вывод `wpctl inspect @DEFAULT_AUDIO_SOURCE@` и возвращает `node.description`.
/// Возвращает None если wpctl не установлен / нет PipeWire / не нашлось description.
#[cfg(target_os = "linux")]
fn wpctl_default_source_description() -> Option<String> {
    let output = std::process::Command::new("wpctl")
        .args(["inspect", "@DEFAULT_AUDIO_SOURCE@"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines() {
        // Формат: `  * node.description = "Built-in Audio Аналоговый стерео"`
        // Также бывает без `*` (если не помечено): `  node.description = "..."`
        let trimmed = line.trim_start_matches(['*', ' ', '\t']);
        if let Some(rest) = trimmed.strip_prefix("node.description") {
            // rest = ` = "Built-in Audio Аналоговый стерео"`
            let value = rest.trim().trim_start_matches('=').trim().trim_matches('"');
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

/// Команды управления записью
pub enum AudioCommand {
    /// Остановить запись и получить результат
    Stop,
    /// Приостановить/возобновить запись (переключатель)
    TogglePause,
}

/// Результат записи и транскрибации
pub struct RecordResult {
    /// Распознанный текст
    pub text: String,
    /// Путь к аудиофайлу в кэше
    pub audio_path: String,
    /// Длительность записи (секунды)
    pub duration_secs: u32,
}

/// Неизменяемые настройки сессии записи (конфиг записи + путь кэша).
/// Owned (без lifetime) — удобно move'ить в `spawn_blocking` вызывающего.
pub struct RecordParams {
    pub sample_rate: u32,
    pub debug: bool,
    pub silence_timeout_secs: u64,
    pub vad_enabled: bool,
    pub vad_silence_secs: u64,
    pub mic_gain: f32,
    pub audio_cache_dir: std::path::PathBuf,
}

/// Каналы и shared-состояние сессии записи (связь с движком/UI).
pub struct RecordChannels {
    pub cmd_rx: std_mpsc::Receiver<AudioCommand>,
    pub audio_level: Arc<AtomicU32>,
    pub event_tx: tokio::sync::broadcast::Sender<EngineEvent>,
}

/// Живой cpal-stream + shared-буферы, заполняемые из аудио-callback.
/// `cpal::Stream` не `Send` — живёт целиком внутри `record_and_transcribe`
/// (которая исполняется в blocking-потоке), не переживает `.await`.
struct CaptureHandles {
    stream: cpal::Stream,
    all_samples: Arc<Mutex<Vec<i16>>>,
    audio_frames_received: Arc<AtomicU32>,
    vosk_rx: Option<std::sync::mpsc::Receiver<Vec<i16>>>,
    /// Реальная частота захвата. Обычно == запрошенной (sample_rate), но при
    /// fallback на родной конфиг устройства (Windows WASAPI shared mode) может
    /// отличаться — её и передаём транскрайберу, чтобы ресэмплинг был корректным.
    capture_sample_rate: u32,
}

/// Применяет программное усиление микрофона с saturation на ±32767.
/// `gain <= 0` или ≈1.0 → `Cow::Borrowed(raw)` (без аллокации). Чистая функция.
fn apply_mic_gain(raw: &[i16], gain: f32) -> Cow<'_, [i16]> {
    if gain > 0.0 && (gain - 1.0).abs() > f32::EPSILON {
        Cow::Owned(
            raw.iter()
                .map(|&s| ((s as f32) * gain).clamp(i16::MIN as f32, i16::MAX as f32) as i16)
                .collect(),
        )
    } else {
        Cow::Borrowed(raw)
    }
}

/// Полная шкала RMS: при таком и выше RMS уровень считается максимальным.
const RMS_FULL_SCALE: f64 = 3000.0;
/// Максимум шкалы уровня громкости (проценты).
const LEVEL_PERCENT_MAX: f64 = 100.0;

/// RMS → уровень громкости 0..100 (для индикатора и VAD через `audio_level`).
/// Пустой вход → `0`. Чистая функция.
fn compute_rms_level(data: &[i16]) -> u32 {
    if data.is_empty() {
        return 0;
    }
    let sum_sq: f64 = data.iter().map(|&s| (s as f64) * (s as f64)).sum();
    let rms = (sum_sq / data.len() as f64).sqrt();
    ((rms / RMS_FULL_SCALE).min(1.0) * LEVEL_PERCENT_MAX) as u32
}

/// Колбэк ошибок cpal-потока. Вынесен в fn (fn-item Copy) — чтобы переиспользовать
/// в нескольких `build_input_stream` без проблем с move замыкания.
fn stream_err_cb(err: cpal::Error) {
    tracing::error!("Ошибка в аудиопотоке: {}", err);
}

/// Сводит интерливленные N-канальные i16-сэмплы в моно (среднее по каналам).
/// `channels <= 1` → копия без изменений. Чистая функция (тестируема).
fn downmix_i16(raw: &[i16], channels: u16) -> Vec<i16> {
    let ch = channels.max(1) as usize;
    if ch == 1 {
        return raw.to_vec();
    }
    raw.chunks_exact(ch)
        .map(|frame| (frame.iter().map(|&s| s as i32).sum::<i32>() / ch as i32) as i16)
        .collect()
}

/// Сводит интерливленные N-канальные f32-сэмплы [-1.0, 1.0] в моно i16
/// (среднее по каналам + масштаб до i16, с saturation). Чистая функция.
fn downmix_f32(raw: &[f32], channels: u16) -> Vec<i16> {
    let ch = channels.max(1) as usize;
    raw.chunks_exact(ch)
        .map(|frame| {
            let avg = frame.iter().sum::<f32>() / ch as f32;
            (avg.clamp(-1.0, 1.0) * i16::MAX as f32) as i16
        })
        .collect()
}

/// Середина диапазона u16-сэмплов (DC offset) при сведении в i16.
const U16_SAMPLE_MIDPOINT: i32 = 32768;

/// Сводит интерливленные N-канальные u16-сэмплы (центр 32768) в моно i16.
/// Чистая функция (тестируема).
fn downmix_u16(raw: &[u16], channels: u16) -> Vec<i16> {
    let ch = channels.max(1) as usize;
    raw.chunks_exact(ch)
        .map(|frame| (frame.iter().map(|&s| s as i32 - U16_SAMPLE_MIDPOINT).sum::<i32>() / ch as i32) as i16)
        .collect()
}

/// Сообщение «микрофон молчит» — платформо-зависимое. На Linux подсказываем ALSA
/// (amixer), на Windows/macOS — проверку устройства записи в системных настройках.
fn mic_silent_message(device_name: &str) -> String {
    #[cfg(target_os = "linux")]
    {
        format!(
            "Микрофон '{}' не передаёт звук (только тишина за 1с). \
             Возможные причины: микрофон замьючен в ALSA-микшере, выбрано неверное устройство, \
             или микрофон физически отключён. Проверьте: `amixer -c 0 sget Capture` — если стоит \
             [off], размьютьте: `amixer -c 0 sset Capture cap` и поднимите усиление: \
             `amixer -c 0 sset 'Internal Mic Boost' 100%`.",
            device_name
        )
    }
    #[cfg(not(target_os = "linux"))]
    {
        format!(
            "Микрофон '{}' не передаёт звук (только тишина за 1с). Проверьте, что выбрано верное \
             устройство записи и приложению разрешён доступ к микрофону в системных настройках звука.",
            device_name
        )
    }
}

/// Причина авто-остановки записи по тишине.
enum StopReason {
    /// VAD: речь была и тишина длилась дольше `vad_silence_secs`.
    Vad,
    /// Общий таймаут безопасности (`max_record_secs`).
    Timeout,
}

/// Чистое решение об авто-остановке. VAD проверяется первым (как в оригинале).
/// Длительности передаются явно (`elapsed()` снаружи) — функция тестируема.
fn should_stop_on_silence(
    vad_enabled: bool,
    speech_detected: bool,
    since_last_speech: Duration,
    vad_timeout: Duration,
    since_last_growth: Duration,
    silence_timeout: Duration,
) -> Option<StopReason> {
    if vad_enabled && speech_detected && since_last_speech >= vad_timeout {
        return Some(StopReason::Vad);
    }
    if since_last_growth >= silence_timeout {
        return Some(StopReason::Timeout);
    }
    None
}

/// Разделяемые приёмники аудио-callback'а: усиление микрофона, уровень (RMS), счётчик
/// «живых» фреймов, буфер всех сэмплов и (для streaming-движков) vosk-канал. Собраны в
/// одну структуру, чтобы не таскать пять связанных аргументов россыпью и клонировать их
/// единым `.clone()` в каждый cpal-callback (все поля — дешёвые `Arc`/`Copy`/`Sender`).
#[derive(Clone)]
struct CaptureSinks {
    mic_gain: f32,
    audio_level: Arc<AtomicU32>,
    audio_frames_received: Arc<AtomicU32>,
    all_samples: Arc<Mutex<Vec<i16>>>,
    vosk_tx: Option<std_mpsc::Sender<Vec<i16>>>,
}

impl CaptureSinks {
    /// Обрабатывает готовый моно-i16 буфер в callback'е: усиление → RMS-уровень →
    /// буфер → streaming-канал. Приёмники берутся из полей `self` (единая точка
    /// переиспользования для колбэков под разные форматы сэмплов i16/f32/u16).
    fn process(&self, mono: &[i16]) {
        let data = apply_mic_gain(mono, self.mic_gain);
        if !data.is_empty() {
            self.audio_level.store(compute_rms_level(&data), Ordering::Relaxed);
            // Любой непустой буфер = поток живой. Считаем кадры независимо от
            // громкости: иначе тихий, но РАБОЧИЙ микрофон (аппаратное
            // шумоподавление, напр. Intel Smart Sound) выглядит «мёртвым» —
            // в тишине rms около нуля, и детекция мёртвого микрофона ложно
            // срабатывала, обрывая запись до первого слова.
            self.audio_frames_received.fetch_add(1, Ordering::Relaxed);
        }
        if let Ok(mut buf) = self.all_samples.lock() {
            buf.extend_from_slice(&data);
        }
        if let Some(tx) = &self.vosk_tx {
            // Err = Vosk-поток уже завершился и стриминг больше не нужен. В
            // realtime-колбэке захвата ошибку ещё и не логируем: это лишняя
            // работа на аудио-потоке, а данные просто отбрасываются.
            let _ = tx.send(data.to_vec());
        }
    }
}

/// Пытается открыть предпочтительный конфиг (моно / `sample_rate` / i16). На Linux
/// (ALSA/PipeWire) открывается штатно и сохраняет прежнее поведение (включая Vosk-
/// streaming с фикс. частотой). Возвращает `Some(stream)` при успехе; `None` — если
/// устройство не приняло конфиг (тогда вызывающий пробует родной конфиг устройства).
/// Ошибку запуска потока (`play`) прокидывает наружу.
fn try_build_preferred_stream(
    device: &cpal::Device,
    sample_rate: u32,
    sinks: &CaptureSinks,
) -> Result<Option<cpal::Stream>, ArcanaError> {
    let preferred = cpal::StreamConfig {
        channels: 1,
        sample_rate,
        buffer_size: cpal::BufferSize::Default,
    };
    let sinks = sinks.clone();
    match device.build_input_stream(
        preferred,
        move |raw: &[i16], _: &cpal::InputCallbackInfo| sinks.process(raw),
        stream_err_cb,
        None,
    ) {
        Ok(stream) => {
            stream
                .play()
                .map_err(|e| ArcanaError::AudioStream(format!("Не удалось запустить аудиопоток: {}", e)))?;
            Ok(Some(stream))
        }
        Err(e) => {
            tracing::warn!(
                "Микрофон не принял конфиг моно/{}Гц/i16 ({}). Пробую родной конфиг устройства \
                 (типично для Windows WASAPI shared mode).",
                sample_rate,
                e
            );
            Ok(None)
        }
    }
}

/// Fallback: открывает родной конфиг устройства (его mix-формат — единственный, что
/// гарантированно открывается в shared-режиме) и сводит его в моно i16 прямо в callback'е.
/// Возвращает поток и реальную частоту захвата (прокидывается в `capture_sample_rate`).
fn build_native_stream(device: &cpal::Device, sinks: &CaptureSinks) -> Result<(cpal::Stream, u32), ArcanaError> {
    let supported = device
        .default_input_config()
        .map_err(|e| ArcanaError::AudioDevice(format!("Не удалось получить конфиг устройства: {}", e)))?;
    let sample_format = supported.sample_format();
    let device_channels = supported.channels();
    let actual_rate = supported.sample_rate();
    let cfg: cpal::StreamConfig = supported.config();
    info!(
        "Аудио-конфиг устройства: {} кан., {} Гц, формат {:?} → сведение в моно i16",
        device_channels, actual_rate, sample_format
    );

    let stream = match sample_format {
        cpal::SampleFormat::I16 => {
            let sinks = sinks.clone();
            device.build_input_stream(
                cfg,
                move |raw: &[i16], _: &cpal::InputCallbackInfo| {
                    let mono = downmix_i16(raw, device_channels);
                    sinks.process(&mono);
                },
                stream_err_cb,
                None,
            )
        }
        cpal::SampleFormat::F32 => {
            let sinks = sinks.clone();
            device.build_input_stream(
                cfg,
                move |raw: &[f32], _: &cpal::InputCallbackInfo| {
                    let mono = downmix_f32(raw, device_channels);
                    sinks.process(&mono);
                },
                stream_err_cb,
                None,
            )
        }
        cpal::SampleFormat::U16 => {
            let sinks = sinks.clone();
            device.build_input_stream(
                cfg,
                move |raw: &[u16], _: &cpal::InputCallbackInfo| {
                    let mono = downmix_u16(raw, device_channels);
                    sinks.process(&mono);
                },
                stream_err_cb,
                None,
            )
        }
        other => {
            return Err(ArcanaError::AudioStream(format!(
                "Формат сэмплов устройства {:?} не поддерживается",
                other
            )));
        }
    }
    .map_err(|e| {
        ArcanaError::AudioStream(format!(
            "Не удалось создать аудиопоток (устройство: {} кан./{} Гц/{:?}): {}",
            device_channels, actual_rate, sample_format, e
        ))
    })?;

    stream
        .play()
        .map_err(|e| ArcanaError::AudioStream(format!("Не удалось запустить аудиопоток: {}", e)))?;

    Ok((stream, actual_rate))
}

/// Создаёт и запускает cpal input-stream: применяет mic_gain, считает RMS-уровень,
/// собирает сэмплы в буфер и (для streaming-движков) шлёт их в vosk-канал. Сначала
/// пробует предпочтительный конфиг (моно/i16), при отказе — родной конфиг устройства.
fn build_capture_stream(
    sample_rate: u32,
    mic_gain: f32,
    streaming: bool,
    audio_level: Arc<AtomicU32>,
) -> Result<CaptureHandles, ArcanaError> {
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or_else(|| ArcanaError::AudioDevice("Нет доступного устройства ввода".into()))?;

    // Счётчик «живых» аудио-фреймов (детекция мёртвого микрофона) + буфер всех
    // сэмплов (Whisper / fallback Vosk) + канал для streaming (Vosk).
    let audio_frames_received = Arc::new(AtomicU32::new(0));
    let all_samples: Arc<Mutex<Vec<i16>>> = Arc::new(Mutex::new(Vec::new()));
    let (vosk_tx, vosk_rx) = if streaming {
        let (tx, rx) = std::sync::mpsc::channel::<Vec<i16>>();
        (Some(tx), Some(rx))
    } else {
        (None, None)
    };

    if mic_gain > 0.0 && (mic_gain - 1.0).abs() > f32::EPSILON {
        info!("Программное усиление микрофона: x{:.2}", mic_gain);
    }

    // Общие приёмники callback'а: клонируются единым `.clone()` в каждое замыкание
    // построения потока. `Arc::clone` для samples/frames — оригиналы уходят в
    // `CaptureHandles`; `audio_level`/`vosk_tx` больше нигде не нужны — отдаём владение.
    let sinks = CaptureSinks {
        mic_gain,
        audio_level,
        audio_frames_received: Arc::clone(&audio_frames_received),
        all_samples: Arc::clone(&all_samples),
        vosk_tx,
    };

    // 1) Предпочтительный конфиг: моно / sample_rate / i16.
    if let Some(stream) = try_build_preferred_stream(&device, sample_rate, &sinks)? {
        return Ok(CaptureHandles {
            stream,
            all_samples,
            audio_frames_received,
            vosk_rx,
            capture_sample_rate: sample_rate,
        });
    }

    // 2) Fallback: родной конфиг устройства (сведение в моно i16 в callback'е).
    let (stream, actual_rate) = build_native_stream(&device, &sinks)?;
    Ok(CaptureHandles {
        stream,
        all_samples,
        audio_frames_received,
        vosk_rx,
        capture_sample_rate: actual_rate,
    })
}

/// Изменяемое состояние цикла записи: флаг паузы, прогресс debug-вывода и тайминги
/// для VAD/таймаута. Вынесено из локалов `record_and_transcribe`, чтобы шаги цикла
/// (`handle_command`) мутировали его по `&mut`.
struct LoopState {
    paused: bool,
    has_output: bool,
    segment_printed: usize,
    max_partial_len: usize,
    last_growth: Instant,
    speech_detected: bool,
    last_speech: Instant,
}

impl LoopState {
    /// Свежее состояние цикла на старте записи.
    fn new() -> Self {
        Self {
            paused: false,
            has_output: false,
            segment_printed: 0,
            max_partial_len: 0,
            last_growth: Instant::now(),
            speech_detected: false,
            last_speech: Instant::now(),
        }
    }
}

/// Иммутабельный control-контекст шага цикла записи: сам cpal-поток (пауза/возобновление),
/// счётчик уровня (обнуляется на паузе / читается для VAD) и debug-флаг вывода. Собран в
/// один объект, чтобы шаги цикла (`handle_command`/`resume`/`pause`/`pump`) не принимали
/// эти три связанных значения россыпью. `Copy` — два поля-ссылки + флаг, дёшево копировать.
#[derive(Clone, Copy)]
struct RecordCtx<'a> {
    stream: &'a cpal::Stream,
    audio_level: &'a AtomicU32,
    debug: bool,
}

/// Обрабатывает одну команду из канала (Stop/TogglePause). Возвращает `true`, если
/// цикл нужно остановить (Stop или Disconnected). Мутирует `state` (пауза/вывод) и
/// управляет cpal-потоком.
fn handle_command(
    cmd_rx: &std_mpsc::Receiver<AudioCommand>,
    ctx: RecordCtx,
    state: &mut LoopState,
) -> Result<bool, ArcanaError> {
    match cmd_rx.try_recv() {
        Ok(AudioCommand::Stop) => Ok(true),
        Ok(AudioCommand::TogglePause) => {
            if state.paused {
                resume_recording(ctx, state)?;
            } else {
                pause_recording(ctx, state)?;
            }
            Ok(false)
        }
        Err(std_mpsc::TryRecvError::Empty) => Ok(false),
        Err(std_mpsc::TryRecvError::Disconnected) => Ok(true),
    }
}

/// Возобновляет cpal-поток после паузы: сбрасывает таймер тишины и печатает
/// `[Запись]` (debug). Вынесено из `handle_command`.
fn resume_recording(ctx: RecordCtx, state: &mut LoopState) -> Result<(), ArcanaError> {
    ctx.stream
        .play()
        .map_err(|e| ArcanaError::AudioStream(format!("Не удалось возобновить аудиопоток: {}", e)))?;
    state.paused = false;
    state.last_growth = Instant::now();
    if ctx.debug {
        if state.has_output {
            eprintln!();
        }
        eprint!("[Запись] ");
        state.has_output = false;
    }
    Ok(())
}

/// Приостанавливает cpal-поток: обнуляет audio level и печатает `[Пауза]`.
/// Вынесено из `handle_command`.
fn pause_recording(ctx: RecordCtx, state: &mut LoopState) -> Result<(), ArcanaError> {
    ctx.stream
        .pause()
        .map_err(|e| ArcanaError::AudioStream(format!("Не удалось приостановить аудиопоток: {}", e)))?;
    state.paused = true;
    ctx.audio_level.store(0, Ordering::Relaxed);
    if ctx.debug && state.has_output {
        eprintln!();
        state.has_output = false;
    }
    eprintln!("[Пауза]");
    Ok(())
}

/// Останавливает поток, проверяет «мёртвый» микрофон, шлёт Transcribing-event,
/// транскрибирует собранные сэмплы, сохраняет raw-кэш и собирает `RecordResult`.
/// Вынесено из `record_and_transcribe` (пост-loop фаза); этапы разнесены по
/// приватным помощникам ниже.
fn finalize_transcription(
    handles: &CaptureHandles,
    transcriber: &dyn Transcriber,
    params: &RecordParams,
    channels: &RecordChannels,
    streaming: bool,
    state: &LoopState,
    recording_start: Instant,
) -> Result<RecordResult, ArcanaError> {
    let recording_duration = stop_capture(handles, channels, state, params.debug, recording_start)?;
    warn_if_mic_silent(handles);
    notify_transcribing(channels);

    let samples = lock_captured_samples(handles)?;
    let result_text = transcribe_and_report(
        transcriber,
        &samples,
        handles.capture_sample_rate,
        streaming,
        params.debug,
        recording_duration,
    )?;

    let audio_path = save_recording_to_cache(params, &samples);

    Ok(RecordResult {
        text: result_text,
        audio_path: audio_path.to_string_lossy().to_string(),
        duration_secs: recording_duration.as_secs() as u32,
    })
}

/// Останавливает cpal-поток после записи: гасит индикатор уровня, best-effort
/// возобновляет поток с паузы (его всё равно останавливает `pause` ниже),
/// закрывает debug-строку и возвращает длительность записи.
fn stop_capture(
    handles: &CaptureHandles,
    channels: &RecordChannels,
    state: &LoopState,
    debug: bool,
    recording_start: Instant,
) -> Result<Duration, ArcanaError> {
    if debug && state.has_output {
        eprintln!();
    }
    eprintln!("[Запись остановлена]");
    channels.audio_level.store(0, Ordering::Relaxed);

    if state.paused {
        // Best-effort возобновление перед остановкой: поток всё равно
        // останавливается pause() ниже, а его ошибка пробрасывается.
        let _ = handles.stream.play();
    }
    handles
        .stream
        .pause()
        .map_err(|e| ArcanaError::AudioStream(format!("Не удалось остановить аудиопоток: {}", e)))?;

    let recording_duration = recording_start.elapsed();
    info!(
        "Запись завершена за {:.1}с. Начинаю транскрибацию...",
        recording_duration.as_secs_f64()
    );
    Ok(recording_duration)
}

/// Предупреждает, если за время записи от микрофона не пришло ни одного кадра
/// (микрофон не подключён или выбрано неверное устройство).
fn warn_if_mic_silent(handles: &CaptureHandles) {
    let frames = handles.audio_frames_received.load(Ordering::Relaxed);
    if frames == 0 {
        tracing::warn!(
            "За время записи не получено аудиоданных. Микрофон не подключён или выбрано неверное устройство."
        );
        eprintln!("[Ошибка] Микрофон не захватил звук. Проверьте подключение и настройки аудиоустройства.");
    }
}

/// Отправляет UI-событие «Транскрибация...». `Err` = нет подписчиков
/// (event loop не запущен/уже закрыт) — штатная ситуация, поэтому игнорируется.
fn notify_transcribing(channels: &RecordChannels) {
    let _ = channels.event_tx.send(EngineEvent::Transcribing);
}

/// Забирает сэмплы, накопленные за запись, под мьютексом.
fn lock_captured_samples(handles: &CaptureHandles) -> Result<MutexGuard<'_, Vec<i16>>, ArcanaError> {
    handles
        .all_samples
        .lock()
        .map_err(|e| ArcanaError::Internal(format!("Mutex отравлен: {}", e)))
}

/// Транскрибирует записанные сэмплы, сбрасывает движок и печатает результат
/// (debug-вывод и INFO-лог с длительностями записи и распознавания).
/// Для streaming (Vosk) данные уже обработаны через accept_waveform, поэтому
/// передаётся пустой slice; для batch (Whisper) — все сэмплы.
/// Частота — РЕАЛЬНАЯ частота захвата (обычно == params.sample_rate, но при
/// fallback на родной конфиг устройства может отличаться) — иначе ресэмплинг
/// до 16 кГц в препроцессинге исказил бы аудио.
fn transcribe_and_report(
    transcriber: &dyn Transcriber,
    samples: &[i16],
    capture_sample_rate: u32,
    streaming: bool,
    debug: bool,
    recording_duration: Duration,
) -> Result<String, ArcanaError> {
    let transcription_start = Instant::now();
    let transcribe_samples = if streaming { &[][..] } else { samples };
    let result_text = transcriber.transcribe(transcribe_samples, capture_sample_rate)?;
    let transcription_duration = transcription_start.elapsed();
    transcriber.reset();

    if debug {
        eprintln!("─────────────────────────────────────────");
        eprintln!(
            "[Результат] {} ({:.1}с)",
            result_text,
            transcription_duration.as_secs_f64()
        );
        eprintln!("─────────────────────────────────────────");
    }
    info!(
        "Финальный результат (запись: {:.1}с, транскрибации: {:.1}с): {}",
        recording_duration.as_secs_f64(),
        transcription_duration.as_secs_f64(),
        result_text
    );
    Ok(result_text)
}

/// Сохраняет аудио записи в кэш для повторной транскрибации другой моделью и
/// возвращает путь к файлу. Ошибка сохранения только логируется.
fn save_recording_to_cache(params: &RecordParams, samples: &[i16]) -> PathBuf {
    let timestamp = chrono::Utc::now().timestamp();
    let audio_filename = format!("{}.raw", timestamp);
    let audio_path = params.audio_cache_dir.join(&audio_filename);
    if let Err(e) = save_raw_audio(&audio_path, samples) {
        tracing::warn!("Не удалось сохранить аудио в кэш: {}", e);
    }
    audio_path
}

/// Скармливает streaming-транскрайберу все сэмплы, накопленные в vosk-канале.
/// Ошибка одного чанка логируется, цикл продолжается (как в оригинале).
fn drain_streaming(rx: &std::sync::mpsc::Receiver<Vec<i16>>, transcriber: &dyn Transcriber) {
    while let Ok(data) = rx.try_recv() {
        if let Err(e) = transcriber.accept_waveform(&data) {
            tracing::error!("Ошибка при обработке аудиоданных: {}", e);
        }
    }
}

/// Печатает приращение partial-текста (debug streaming) и обновляет `last_growth`
/// при росте текста. Вынесено из тела цикла — был самый вложенный блок.
fn print_streaming_partial(transcriber: &dyn Transcriber, state: &mut LoopState) {
    let partial_text = transcriber.partial_result();
    if partial_text.is_empty() {
        return;
    }
    let char_count = partial_text.chars().count();
    if char_count > state.segment_printed {
        let new_chars: String = partial_text.chars().skip(state.segment_printed).collect();
        eprint!("{}", new_chars);
        state.has_output = true;
        state.segment_printed = char_count;
    }
    if partial_text.len() > state.max_partial_len {
        state.max_partial_len = partial_text.len();
        state.last_growth = Instant::now();
    }
}

/// Один шаг прогресса (не на паузе): для streaming-движка скармливает сэмплы и
/// (в debug) печатает partial; для batch-движка обновляет таймер тишины по уровню.
fn pump_audio_progress(handles: &CaptureHandles, transcriber: &dyn Transcriber, ctx: RecordCtx, state: &mut LoopState) {
    if let Some(ref rx) = handles.vosk_rx {
        drain_streaming(rx, transcriber);
        if ctx.debug {
            print_streaming_partial(transcriber, state);
        }
    } else if ctx.audio_level.load(Ordering::Relaxed) > 0 {
        // batch (Whisper/GigaAM): таймаут тишины по audio level
        state.last_growth = Instant::now();
    }
}

/// Уровень громкости (0..100), выше которого кадр считается речью (VAD).
const SPEECH_LEVEL_THRESHOLD: u32 = 5;

/// Обновляет VAD-трекинг речи по текущему уровню (>5 = речь) и возвращает причину
/// авто-стопа, если она наступила. Чистое решение делегируется `should_stop_on_silence`.
fn track_speech_and_check_stop(
    audio_level: &AtomicU32,
    params: &RecordParams,
    vad_timeout: Duration,
    silence_timeout: Duration,
    state: &mut LoopState,
) -> Option<StopReason> {
    if audio_level.load(Ordering::Relaxed) > SPEECH_LEVEL_THRESHOLD {
        state.speech_detected = true;
        state.last_speech = Instant::now();
    }
    should_stop_on_silence(
        params.vad_enabled,
        state.speech_detected,
        state.last_speech.elapsed(),
        vad_timeout,
        state.last_growth.elapsed(),
        silence_timeout,
    )
}

/// Записывает аудио с микрофона и транскрибирует через выбранный движок.
/// Блокирующая функция — ждёт команд через `cmd_rx`.
/// Автоматически останавливается при тишине (VAD) или по таймауту.
/// Грейс-окно живости микрофона: ждёт первый аудио-буфер (до ~1.5с) на УЖЕ
/// запущенном потоке записи. `Ok` — поток отдал хотя бы один кадр; `Err` —
/// за окно не пришло ни одного кадра (микрофон мёртв/отключён/замьючен).
///
/// Заменяет прежний throwaway-probe `check_microphone`: проверка идёт на ТОМ ЖЕ
/// потоке, что и запись, без двойного cold-start, и поток всё это время копит
/// сэмплы — начало фразы не теряется. Счётчик растёт на любом непустом буфере
/// (см. `process_captured`), поэтому рабочий-но-тихий микрофон (аппаратное
/// шумоподавление) проходит сразу, а не ждёт первого слова.
/// Число опросов грейс-окна живости микрофона (15 × 100 мс ≈ 1.5 с).
const MIC_ALIVE_ATTEMPTS: u32 = 15;
/// Пауза между опросами живости микрофона.
const MIC_ALIVE_POLL_MS: u64 = 100;

fn ensure_mic_alive(handles: &CaptureHandles, device_name: &str) -> Result<(), ArcanaError> {
    for _ in 0..MIC_ALIVE_ATTEMPTS {
        if handles.audio_frames_received.load(Ordering::Relaxed) > 0 {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(MIC_ALIVE_POLL_MS));
    }
    Err(ArcanaError::AudioDevice(mic_silent_message(device_name)))
}

/// Полный цикл «запись → транскрибация» одного сеанса: открывает cpal-поток с default-
/// микрофона, проверяет его живость, крутит control-loop (команды стоп/пауза, стриминг
/// partial-результатов или batch-обработка по `transcriber.supports_streaming()`,
/// VAD/silence-таймауты из `params`) и финализирует распознанный текст. Возвращает
/// `RecordResult` с текстом и метаданными сеанса либо `ArcanaError` при сбое устройства/движка.
pub fn record_and_transcribe(
    params: RecordParams,
    channels: RecordChannels,
    transcriber: &dyn Transcriber,
) -> Result<RecordResult, ArcanaError> {
    let recording_start = std::time::Instant::now();
    let (handles, streaming) = start_capture(transcriber, &params, &channels.audio_level)?;

    let mut state = LoopState::new();

    if params.debug {
        eprint!("[Запись] ");
    }

    // Control-контекст цикла: поток + уровень + debug-флаг (иммутабельные ссылки).
    let ctx = RecordCtx {
        stream: &handles.stream,
        audio_level: &channels.audio_level,
        debug: params.debug,
    };

    run_record_loop(&handles, &channels, transcriber, &params, ctx, &mut state)?;

    finalize_transcription(
        &handles,
        transcriber,
        &params,
        &channels,
        streaming,
        &state,
        recording_start,
    )
}

/// Открывает cpal-поток с default-микрофона и дожидается первого кадра
/// (грейс-окно живости). Возвращает handles и признак streaming-движка.
fn start_capture(
    transcriber: &dyn Transcriber,
    params: &RecordParams,
    audio_level: &Arc<AtomicU32>,
) -> Result<(CaptureHandles, bool), ArcanaError> {
    let device_name = default_input_device_name().unwrap_or_else(|| "неизвестно".into());
    info!("Микрофон: {}", device_name);
    info!("Начинаю запись...");

    let streaming = transcriber.supports_streaming();
    // Настройка и запуск cpal-потока вынесены в build_capture_stream.
    let handles = build_capture_stream(params.sample_rate, params.mic_gain, streaming, Arc::clone(audio_level))?;

    ensure_mic_alive(&handles, &device_name)?;
    info!("Микрофон '{}' работает", device_name);
    info!("Идет запись... (нажмите хоткей для останова или ждите таймаут)");
    Ok((handles, streaming))
}

/// Пауза тика control-loop записи (проверка команд, прогресс, авто-стоп).
const RECORD_LOOP_TICK_MS: u64 = 200;

/// Крутит control-loop записи до команды останова, VAD-авто-стопа или общего
/// таймаута. Вынесено из `record_and_transcribe`, чтобы сессия читалась как
/// подготовка → цикл → финализация.
fn run_record_loop(
    handles: &CaptureHandles,
    channels: &RecordChannels,
    transcriber: &dyn Transcriber,
    params: &RecordParams,
    ctx: RecordCtx,
    state: &mut LoopState,
) -> Result<(), ArcanaError> {
    let silence_timeout = Duration::from_secs(params.silence_timeout_secs);
    // VAD: авто-стоп при тишине после речи
    let vad_timeout = Duration::from_secs(params.vad_silence_secs);

    loop {
        // Проверяем команды (неблокирующий). true → остановить запись.
        if handle_command(&channels.cmd_rx, ctx, state)? {
            break;
        }

        // Во время паузы не обрабатываем partial и не считаем тишину
        if state.paused {
            thread::sleep(Duration::from_millis(RECORD_LOOP_TICK_MS));
            continue;
        }

        // Шаг прогресса: streaming partial / batch silence-timer.
        pump_audio_progress(handles, transcriber, ctx, state);

        // Авто-стоп: VAD (речь + тишина) или общий таймаут безопасности.
        if let Some(reason) =
            track_speech_and_check_stop(&channels.audio_level, params, vad_timeout, silence_timeout, state)
        {
            log_stop_reason(reason, params);
            break;
        }

        thread::sleep(Duration::from_millis(RECORD_LOOP_TICK_MS));
    }
    Ok(())
}

/// Пишет в лог причину авто-остановки записи.
fn log_stop_reason(reason: StopReason, params: &RecordParams) {
    match reason {
        StopReason::Vad => info!("VAD: авто-стоп (речь обнаружена, тишина {}с).", params.vad_silence_secs),
        StopReason::Timeout => info!("Запись останавливается по таймауту ({}с).", params.silence_timeout_secs),
    }
}

/// Сохраняет сырые i16 сэмплы в файл
fn save_raw_audio(path: &std::path::Path, samples: &[i16]) -> Result<(), ArcanaError> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| ArcanaError::Internal(format!("Не удалось создать директорию: {}", e)))?;
    }
    let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    let mut file =
        std::fs::File::create(path).map_err(|e| ArcanaError::Internal(format!("Не удалось создать файл: {}", e)))?;
    file.write_all(&bytes)
        .map_err(|e| ArcanaError::Internal(format!("Не удалось записать аудио: {}", e)))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_apply_mic_gain_amplifies() {
        let out = apply_mic_gain(&[100, -100], 2.0);
        assert!(matches!(out, Cow::Owned(_)));
        assert_eq!(out.as_ref(), &[200, -200]);
    }

    #[test]
    fn test_apply_mic_gain_saturates() {
        // 30000 * 2 = 60000 → клампится в i16::MAX.
        let out = apply_mic_gain(&[30000], 2.0);
        assert_eq!(out.as_ref(), &[i16::MAX]);
    }

    #[test]
    fn test_apply_mic_gain_passthrough() {
        // gain ≈ 1.0 → без аллокации (borrow).
        let out = apply_mic_gain(&[5, -5], 1.0);
        assert!(matches!(out, Cow::Borrowed(_)));
        assert_eq!(out.as_ref(), &[5, -5]);
    }

    #[test]
    fn test_downmix_i16_mono_passthrough() {
        // channels=1 → копия без изменений.
        assert_eq!(downmix_i16(&[1, -2, 3], 1), vec![1, -2, 3]);
    }

    #[test]
    fn test_downmix_i16_stereo_averages() {
        // Стерео [L,R,L,R] → среднее по парам.
        assert_eq!(downmix_i16(&[100, 200, -100, -300], 2), vec![150, -200]);
    }

    #[test]
    fn test_downmix_f32_stereo_to_i16() {
        // f32 [-1,1] стерео → среднее + scale до i16. (1.0+0.0)/2=0.5 → 16383.
        let out = downmix_f32(&[1.0, 0.0, -1.0, -1.0], 2);
        assert_eq!(out, vec![(0.5 * i16::MAX as f32) as i16, -i16::MAX]);
    }

    #[test]
    fn test_downmix_u16_centers_to_i16() {
        // u16 центр 32768 → i16 центр 0. Моно [32768, 65535] → [0, 32767].
        assert_eq!(downmix_u16(&[32768, 65535], 1), vec![0, 32767]);
    }

    #[test]
    fn test_compute_rms_level() {
        // Тишина → уровень 0 (но это НЕ признак мёртвого микрофона — живость
        // считается по факту прихода буфера в process_captured, не по громкости).
        assert_eq!(compute_rms_level(&[0; 160]), 0);
        // rms = 3000 → level = (3000/3000).min(1.0)*100 = 100.
        assert_eq!(compute_rms_level(&[3000; 160]), 100);
        // Пустой вход.
        assert_eq!(compute_rms_level(&[]), 0);
    }

    #[test]
    fn test_should_stop_on_silence() {
        let s = Duration::from_secs;
        // VAD: речь была, тишина дольше vad_timeout → Vad (проверяется первым).
        assert!(matches!(
            should_stop_on_silence(true, true, s(3), s(2), s(1), s(10)),
            Some(StopReason::Vad)
        ));
        // Общий таймаут: тишины по VAD нет, но last_growth превысил silence_timeout.
        assert!(matches!(
            should_stop_on_silence(false, true, s(5), s(2), s(11), s(10)),
            Some(StopReason::Timeout)
        ));
        // Речи не было — VAD не срабатывает, таймаут не достигнут → None.
        assert!(should_stop_on_silence(true, false, s(9), s(2), s(1), s(10)).is_none());
    }

    #[test]
    fn test_mic_silent_message_includes_device_name() {
        // Имя устройства должно попадать в user-facing сообщение о мёртвом микрофоне
        // (пользователь по нему понимает, какое устройство проверять).
        let msg = mic_silent_message("Anker SoundCore Headset");
        assert!(msg.contains("Anker SoundCore Headset"));
        assert!(msg.contains("не передаёт звук"));
        // На Linux сообщение даёт конкретные amixer-подсказки для размьюта Capture.
        #[cfg(target_os = "linux")]
        assert!(msg.contains("amixer"));
    }

    #[test]
    fn test_save_raw_audio_roundtrip_le_bytes() {
        // save_raw_audio пишет i16-сэмплы как little-endian байты (сырой поток без
        // заголовка). Проверяем round-trip и создание вложенной директории.
        let dir = std::env::temp_dir().join(format!("arcanaglyph_test_save_raw_{}", std::process::id()));
        let path = dir.join("nested").join("audio.raw");
        let samples: Vec<i16> = vec![0, 1, -1, i16::MAX, i16::MIN, 12345];

        save_raw_audio(&path, &samples).expect("save_raw_audio должна создать директорию и файл");

        let bytes = std::fs::read(&path).expect("файл записан");
        let expected: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        assert_eq!(bytes, expected);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
