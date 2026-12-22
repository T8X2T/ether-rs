//! I2S Speaker (RTTTL & PCM WAV player) and PDM Microphone `.WAV` recorder task.
//!
//! Board-owned audio/display mux arbitration keeps speaker playback from racing display updates.

use crate::{
    boards::active::AudioResources,
    boards::api::AudioDisplayMuxContract,
    hal::bus::SPI_TRANSACTION_GATE,
    modules::{
        audio::{
            fft::FFT_SIZE,
            rtttl::{BUILTIN_RTTTLS, RtttlIter, ToneSynth, WaveShape},
            wav::{build_wav_header, parse_wav_header, pcm_chunk_to_i2s_stereo},
        },
        audio_mic::{MIC_PCM_RATE_HZ, PDM_BYTES_PER_SAMPLE, PdmDecimator, compute_vu_pct},
    },
    sys::{
        bus::{
            APP_EVENTS, AUDIO_BUSY, AUDIO_COMMANDS, AUDIO_REC_SECS, AUDIO_VU_PCT, AppEvent,
            AudioCommand, WebUiSdRequest, WebUiSdResponse, webui_sd_rpc, webui_sd_rpc_read,
            webui_sd_rpc_write,
        },
        staging::AUDIO_SPECTRUM_STAGING,
    },
};
use core::{
    fmt::Write as _,
    sync::atomic::{AtomicU8, Ordering},
};
use embassy_time::{Duration, Instant, Timer};
use esp_hal::{
    dma::DmaDescriptor,
    i2s::master::{DataFormat, I2s, Standard},
    time::Rate,
};
use heapless::String;
use static_cell::StaticCell;

const DMA_CIRCULAR_BYTES: usize = 8192;
const DMA_DESC_COUNT: usize = 4;
const SYNTH_SAMPLE_RATE_HZ: u32 = 16_000;
/// 32 kHz stereo 16-bit Philips BCLK = `32_000 * 2 * 16 = 1.024 MHz` PDM clock (`64x` of 16 kHz).
const PDM_I2S_FRAME_RATE_HZ: u32 = 32_000;
const MAX_MIC_REC_SECS: u32 = 60;

static AUDIO_VOLUME: AtomicU8 = AtomicU8::new(70);

#[repr(C, align(4))]
struct AudioScratch {
    dma_buf: [u8; DMA_CIRCULAR_BYTES],
    rtttl_buf: [u8; 1024],
    sd_chunk: [u8; 512],
    stereo_pcm: [i16; 512], // 256 stereo frames = 1024 bytes
    pdm_pop_buf: [u8; 1024],
    pdm_rem_buf: [u8; PDM_BYTES_PER_SAMPLE],
    mono_pcm: [i16; 256], // 256 mono i16 samples = 512 bytes (1 SD sector)
    wav_sector: [u8; 512],
}

impl AudioScratch {
    #[allow(clippy::mut_from_ref)]
    fn init_in_place(cell: &'static StaticCell<Self>) -> &'static mut Self {
        let slot = cell.uninit();
        // SAFETY: `StaticCell::uninit()` enforces one-time exclusive initialization via an atomic
        // flag, and all fields of `AudioScratch` are primitive byte/i16 arrays for which all-zero
        // bytes are a valid bit pattern. Initializing in-place avoids a 12.8 KiB stack temporary.
        unsafe {
            core::ptr::write_bytes(slot.as_mut_ptr(), 0, 1);
            slot.assume_init_mut()
        }
    }
}

static AUDIO_SCRATCH: StaticCell<AudioScratch> = StaticCell::new();
static mut TX_DESCRIPTORS: [DmaDescriptor; DMA_DESC_COUNT] = [DmaDescriptor::EMPTY; DMA_DESC_COUNT];
static mut RX_DESCRIPTORS: [DmaDescriptor; DMA_DESC_COUNT] = [DmaDescriptor::EMPTY; DMA_DESC_COUNT];

/// SAFETY: Only called inside `audio_task` after any previous `I2sWriteDmaTransferAsync` and
/// `I2s` instance have been completely dropped and `I2S0` disabled.
unsafe fn tx_descriptors_exclusive() -> &'static mut [DmaDescriptor] {
    unsafe { &mut *core::ptr::addr_of_mut!(TX_DESCRIPTORS) }
}

/// SAFETY: Only called inside `audio_task` after any previous `I2sReadDmaTransferAsync` and
/// `I2s` instance have been completely dropped and `I2S0` disabled.
unsafe fn rx_descriptors_exclusive() -> &'static mut [DmaDescriptor] {
    unsafe { &mut *core::ptr::addr_of_mut!(RX_DESCRIPTORS) }
}

#[embassy_executor::task]
pub async fn audio_task(mut audio: AudioResources) {
    let scratch = AudioScratch::init_in_place(&AUDIO_SCRATCH);

    // Let the selected board restore its shared audio/display resources to idle.
    audio.restore_display_idle();

    let mut deferred_cmd: Option<AudioCommand> = None;

    loop {
        let cmd = match deferred_cmd.take() {
            Some(c) => c,
            None => AUDIO_COMMANDS.receive().await,
        };

        match cmd {
            AudioCommand::SetVolume(v) => {
                AUDIO_VOLUME.store(v.min(100), Ordering::Relaxed);
            }
            AudioCommand::Stop => {
                AUDIO_BUSY.store(false, Ordering::Release);
            }
            AudioCommand::PlayBuiltinRtttl { idx, sine } => {
                let (_, melody) = BUILTIN_RTTTLS[(idx as usize) % BUILTIN_RTTTLS.len()];
                let shape = if sine {
                    WaveShape::SineApprox
                } else {
                    WaveShape::Square
                };
                deferred_cmd = play_rtttl_str(&mut audio, scratch, melody, shape).await;
            }
            AudioCommand::PlayRtttlInline { rtttl, sine } => {
                let shape = if sine {
                    WaveShape::SineApprox
                } else {
                    WaveShape::Square
                };
                deferred_cmd = play_rtttl_str(&mut audio, scratch, rtttl.as_str(), shape).await;
            }
            AudioCommand::PlayTone {
                freq_hz,
                duration_ms,
            } => {
                deferred_cmd =
                    play_single_tone(&mut audio, scratch, freq_hz, duration_ms.clamp(20, 5000))
                        .await;
            }
            AudioCommand::PlayRtttlFile {
                path,
                filename,
                sine,
            } => {
                let Some((n, _)) = webui_sd_rpc_read(
                    WebUiSdRequest::ReadChunk {
                        path,
                        filename,
                        offset: 0,
                        max_len: 512,
                    },
                    &mut scratch.rtttl_buf[..512],
                )
                .await
                else {
                    let _ = APP_EVENTS.try_send(AppEvent::AudioStatus("SD RTTTL Read Err"));
                    continue;
                };
                let Ok(text_tmp) = core::str::from_utf8(&scratch.rtttl_buf[..n]) else {
                    let _ = APP_EVENTS.try_send(AppEvent::AudioStatus("Invalid RTTTL UTF-8"));
                    continue;
                };
                if RtttlIter::parse(text_tmp).is_none() {
                    let _ = APP_EVENTS.try_send(AppEvent::AudioStatus("Invalid RTTTL Header"));
                    continue;
                }
                let copy_len = n.min(scratch.sd_chunk.len());
                scratch.sd_chunk[..copy_len].copy_from_slice(&scratch.rtttl_buf[..copy_len]);
                // Trim to a valid UTF-8 boundary if truncated at 512 bytes.
                let mut valid_len = copy_len;
                while valid_len > 0 && core::str::from_utf8(&scratch.sd_chunk[..valid_len]).is_err() {
                    valid_len -= 1;
                }
                let shape = if sine {
                    WaveShape::SineApprox
                } else {
                    WaveShape::Square
                };
                // Copy into a stack-free local slice by splitting `scratch` borrow cleanly:
                // `play_rtttl_str` only uses `scratch.dma_buf`, `scratch.stereo_pcm`, `scratch.rtttl_buf`.
                let mut rtttl_slice = [0u8; 512];
                rtttl_slice[..valid_len].copy_from_slice(&scratch.sd_chunk[..valid_len]);
                let rtttl_str = core::str::from_utf8(&rtttl_slice[..valid_len]).unwrap_or("");
                deferred_cmd = play_rtttl_str(&mut audio, scratch, rtttl_str, shape).await;
            }
            AudioCommand::PlayWav { path, filename } => {
                deferred_cmd =
                    play_wav_file(&mut audio, scratch, path.as_str(), filename.as_str()).await;
            }
            AudioCommand::StartMicRec => {
                deferred_cmd = record_pdm_mic_wav(&mut audio, scratch).await;
            }
            AudioCommand::StartSpectrum => {
                deferred_cmd = run_mic_spectrum(&mut audio, scratch).await;
            }
        }
    }
}

/// Checks `AUDIO_COMMANDS` without blocking: handles `SetVolume` inline, returns `Some(next)` if
/// playback/recording should abort (on `Stop` or a new audio command).
fn poll_interrupt_cmd() -> Option<Option<AudioCommand>> {
    while let Ok(cmd) = AUDIO_COMMANDS.try_receive() {
        match cmd {
            AudioCommand::SetVolume(v) => {
                AUDIO_VOLUME.store(v.min(100), Ordering::Relaxed);
            }
            AudioCommand::Stop => return Some(None),
            other => return Some(Some(other)),
        }
    }
    None
}

fn i16_slice_as_le_bytes<'a>(pcm: &'a [i16], out: &'a mut [u8]) -> &'a [u8] {
    let n = pcm.len().min(out.len() / 2);
    for (i, &s) in pcm[..n].iter().enumerate() {
        let le = s.to_le_bytes();
        out[i * 2] = le[0];
        out[i * 2 + 1] = le[1];
    }
    &out[..n * 2]
}

async fn play_rtttl_str(
    audio: &mut AudioResources,
    scratch: &mut AudioScratch,
    rtttl_src: &str,
    shape: WaveShape,
) -> Option<AudioCommand> {
    let Some(iter) = RtttlIter::parse(rtttl_src) else {
        let _ = APP_EVENTS.try_send(AppEvent::AudioStatus("Bad RTTTL Format"));
        return None;
    };
    play_note_stream(audio, scratch, iter, shape).await
}

async fn play_single_tone(
    audio: &mut AudioResources,
    scratch: &mut AudioScratch,
    freq_hz: u16,
    duration_ms: u16,
) -> Option<AudioCommand> {
    let note = crate::modules::audio::rtttl::RtttlNote {
        freq_hz,
        duration_ms,
    };
    play_note_stream(
        audio,
        scratch,
        core::iter::once(note),
        WaveShape::SineApprox,
    )
    .await
}

async fn play_note_stream<I>(
    audio: &mut AudioResources,
    scratch: &mut AudioScratch,
    iter: I,
    shape: WaveShape,
) -> Option<AudioCommand>
where
    I: Iterator<Item = crate::modules::audio::rtttl::RtttlNote>,
{
    let mux = audio.display_mux;
    let _audio_mux_guard = mux.lock().await;
    mux.set_speaker_active(true);
    AUDIO_BUSY.store(true, Ordering::Release);
    // Let any in-flight display transaction finish before speaker playback.
    {
        let _spi_barrier = SPI_TRANSACTION_GATE.lock().await;
    }

    let mut deferred: Option<AudioCommand> = None;
    {
        scratch.dma_buf.fill(0);
        let i2s = I2s::new(
            audio.i2s0.reborrow(),
            Standard::Philips,
            DataFormat::Data16Channel16,
            Rate::from_hz(SYNTH_SAMPLE_RATE_HZ),
            audio.dma_ch1.reborrow(),
        )
        .into_async()
        .with_mclk(audio.mclk_mic_clk.reborrow());

        let i2s_tx = i2s
            .i2s_tx
            .with_bclk(audio.bclk.reborrow())
            .with_ws(audio.speaker_ws.reborrow())
            .with_dout(audio.dout.reborrow())
            // SAFETY: `audio_task` is the sole owner of `I2S0`/`DMA_CH1` TX descriptors, and no
            // concurrent I2S TX transfer is active while building this channel.
            .build(unsafe { tx_descriptors_exclusive() });

        if let Ok(mut transfer) = i2s_tx.write_dma_circular_async(&mut scratch.dma_buf) {
            let mut synth = ToneSynth::new(SYNTH_SAMPLE_RATE_HZ, shape);

            'notes: for note in iter {
                let total_frames =
                    ((SYNTH_SAMPLE_RATE_HZ * (note.duration_ms as u32)) / 1000).max(64);
                // Articulate consecutive identical notes with a tiny 12 ms gap
                let gap_frames = ((SYNTH_SAMPLE_RATE_HZ * 12) / 1000).min(total_frames / 4);
                let tone_frames = total_frames.saturating_sub(gap_frames);
                let mut produced: u32 = 0;

                while produced < total_frames {
                    if let Some(next_cmd) = poll_interrupt_cmd() {
                        deferred = next_cmd;
                        break 'notes;
                    }
                    let batch_frames = ((total_frames - produced) as usize).min(256);
                    let vol = AUDIO_VOLUME.load(Ordering::Relaxed);
                    let freq = if produced < tone_frames {
                        note.freq_hz
                    } else {
                        0
                    };
                    let words = synth.render_stereo(
                        freq,
                        vol,
                        produced,
                        tone_frames,
                        &mut scratch.stereo_pcm[..batch_frames * 2],
                    );
                    let bytes =
                        i16_slice_as_le_bytes(&scratch.stereo_pcm[..words], &mut scratch.rtttl_buf);
                    let mut sent = 0usize;
                    while sent < bytes.len() {
                        if let Some(next_cmd) = poll_interrupt_cmd() {
                            deferred = next_cmd;
                            break 'notes;
                        }
                        match transfer.push(&bytes[sent..]).await {
                            Ok(n) if n > 0 => sent += n,
                            Ok(_) => Timer::after(Duration::from_millis(1)).await,
                            Err(_) => break 'notes,
                        }
                    }
                    produced = produced.saturating_add(batch_frames as u32);
                }
            }

            // Ramp trailing DMA tail to silence so stopping the Class-D amp produces no click
            scratch.rtttl_buf.fill(0);
            let _ = transfer.push(&scratch.rtttl_buf).await;
            Timer::after(Duration::from_millis(20)).await;
        }
    }

    // Restore board-owned shared resources and trigger display reinitialization
    audio.restore_display_idle();
    Timer::after(Duration::from_millis(15)).await;

    AUDIO_BUSY.store(false, Ordering::Release);
    mux.set_speaker_active(false);
    mux.notify_display_reinit();

    deferred
}

async fn play_wav_file(
    audio: &mut AudioResources,
    scratch: &mut AudioScratch,
    path: &str,
    filename: &str,
) -> Option<AudioCommand> {
    let mut p_req: String<128> = String::new();
    let _ = p_req.push_str(path);
    let mut f_req: String<64> = String::new();
    let _ = f_req.push_str(filename);

    let Some((hdr_read, _)) = webui_sd_rpc_read(
        WebUiSdRequest::ReadChunk {
            path: p_req.clone(),
            filename: f_req.clone(),
            offset: 0,
            max_len: 512,
        },
        &mut scratch.sd_chunk,
    )
    .await
    else {
        let _ = APP_EVENTS.try_send(AppEvent::AudioStatus("SD WAV Read Err"));
        return None;
    };

    let Some(hdr) = parse_wav_header(&scratch.sd_chunk[..hdr_read]) else {
        let _ = APP_EVENTS.try_send(AppEvent::AudioStatus("Unsupported WAV"));
        return None;
    };
    let bpf = hdr.bytes_per_frame();
    if bpf == 0 || hdr.data_bytes == 0 {
        let _ = APP_EVENTS.try_send(AppEvent::AudioStatus("Empty WAV File"));
        return None;
    }

    let mux = audio.display_mux;
    let _audio_mux_guard = mux.lock().await;
    mux.set_speaker_active(true);
    AUDIO_BUSY.store(true, Ordering::Release);
    {
        let _spi_barrier = SPI_TRANSACTION_GATE.lock().await;
    }

    let mut deferred: Option<AudioCommand> = None;
    {
        scratch.dma_buf.fill(0);
        let i2s = I2s::new(
            audio.i2s0.reborrow(),
            Standard::Philips,
            DataFormat::Data16Channel16,
            Rate::from_hz(hdr.sample_rate),
            audio.dma_ch1.reborrow(),
        )
        .into_async()
        .with_mclk(audio.mclk_mic_clk.reborrow());

        let i2s_tx = i2s
            .i2s_tx
            .with_bclk(audio.bclk.reborrow())
            .with_ws(audio.speaker_ws.reborrow())
            .with_dout(audio.dout.reborrow())
            // SAFETY: `audio_task` is the sole owner of `I2S0`/`DMA_CH1` TX descriptors, and no
            // concurrent I2S TX transfer is active while building this channel.
            .build(unsafe { tx_descriptors_exclusive() });

        if let Ok(mut transfer) = i2s_tx.write_dma_circular_async(&mut scratch.dma_buf) {
            let mut offset = hdr.data_offset;
            let end_offset = hdr.data_offset.saturating_add(hdr.data_bytes);
            // Ensure read chunk size is an exact multiple of `bytes_per_frame`
            let aligned_read = ((512 / bpf) * bpf).max(bpf) as u16;

            'stream: while offset < end_offset {
                if let Some(next_cmd) = poll_interrupt_cmd() {
                    deferred = next_cmd;
                    break 'stream;
                }
                let rem = (end_offset - offset).min(aligned_read as u32) as u16;
                let Some((n, eof)) = webui_sd_rpc_read(
                    WebUiSdRequest::ReadChunk {
                        path: p_req.clone(),
                        filename: f_req.clone(),
                        offset,
                        max_len: rem,
                    },
                    &mut scratch.sd_chunk,
                )
                .await
                else {
                    break 'stream;
                };
                if n < bpf {
                    break 'stream;
                }

                let mut raw_pos = 0usize;
                while raw_pos + bpf <= n {
                    let vol = AUDIO_VOLUME.load(Ordering::Relaxed);
                    let (used, words) = pcm_chunk_to_i2s_stereo(
                        &hdr,
                        &scratch.sd_chunk[raw_pos..n],
                        vol,
                        &mut scratch.stereo_pcm,
                    );
                    if used == 0 || words == 0 {
                        break;
                    }
                    raw_pos += used;
                    let bytes =
                        i16_slice_as_le_bytes(&scratch.stereo_pcm[..words], &mut scratch.rtttl_buf);
                    let mut sent = 0usize;
                    while sent < bytes.len() {
                        if let Some(next_cmd) = poll_interrupt_cmd() {
                            deferred = next_cmd;
                            break 'stream;
                        }
                        match transfer.push(&bytes[sent..]).await {
                            Ok(pushed) if pushed > 0 => sent += pushed,
                            Ok(_) => Timer::after(Duration::from_millis(1)).await,
                            Err(_) => break 'stream,
                        }
                    }
                }

                offset = offset.saturating_add(n as u32);
                if eof {
                    break 'stream;
                }
            }

            scratch.rtttl_buf.fill(0);
            let _ = transfer.push(&scratch.rtttl_buf).await;
            Timer::after(Duration::from_millis(20)).await;
        }
    }

    audio.restore_display_idle();
    Timer::after(Duration::from_millis(15)).await;

    AUDIO_BUSY.store(false, Ordering::Release);
    mux.set_speaker_active(false);
    mux.notify_display_reinit();

    deferred
}

async fn record_pdm_mic_wav(
    audio: &mut AudioResources,
    scratch: &mut AudioScratch,
) -> Option<AudioCommand> {
    let Some(WebUiSdResponse::Seq(seq)) = webui_sd_rpc(WebUiSdRequest::NextAudioSeq).await else {
        let _ = APP_EVENTS.try_send(AppEvent::AudioStatus("No SD Card"));
        return None;
    };
    if seq == 0 {
        let _ = APP_EVENTS.try_send(AppEvent::AudioStatus("No SD Card"));
        return None;
    }

    let mut short_name: String<16> = String::new();
    let _ = write!(short_name, "REC_{:04}.WAV", seq.min(9999));
    let mut audio_path: String<128> = String::new();
    let _ = audio_path.push_str("/ether/audio");
    let mut file_64: String<64> = String::new();
    let _ = file_64.push_str(short_name.as_str());

    let init_hdr = build_wav_header(MIC_PCM_RATE_HZ, 1, 16, 0);
    if !matches!(
        webui_sd_rpc_write(
            &init_hdr,
            WebUiSdRequest::WriteChunk {
                path: audio_path.clone(),
                filename: file_64.clone(),
                len: 44,
                truncate: true,
            },
        )
        .await,
        Some(WebUiSdResponse::Ok(true))
    ) {
        let _ = APP_EVENTS.try_send(AppEvent::AudioStatus("SD Create WAV Err"));
        return None;
    }

    AUDIO_VU_PCT.store(0, Ordering::Release);
    AUDIO_REC_SECS.store(0, Ordering::Release);
    AUDIO_BUSY.store(true, Ordering::Release);

    let mut deferred: Option<AudioCommand> = None;
    let mut total_pcm_bytes: u32 = 0;
    let max_pcm_bytes: u32 = MAX_MIC_REC_SECS * MIC_PCM_RATE_HZ * 2;

    {
        scratch.dma_buf.fill(0xAA);
        // Configure input-only I2S without driving the shared speaker/display pin.
        // `32_000 * 2 * 16 = 1.024 MHz` continuous PDM clock on GPIO39, 1-bit PDM DIN on GPIO42.
        let i2s = I2s::new(
            audio.i2s0.reborrow(),
            Standard::Philips,
            DataFormat::Data16Channel16,
            Rate::from_hz(PDM_I2S_FRAME_RATE_HZ),
            audio.dma_ch1.reborrow(),
        )
        .into_async();

        let i2s_rx = i2s
            .i2s_rx
            .with_bclk(audio.mclk_mic_clk.reborrow())
            .with_din(audio.mic_data.reborrow())
            // SAFETY: `audio_task` is the sole owner of `I2S0`/`DMA_CH1` RX descriptors, and no
            // concurrent I2S RX transfer is active while building this channel.
            .build(unsafe { rx_descriptors_exclusive() });

        if let Ok(mut transfer) = i2s_rx.read_dma_circular_async(&mut scratch.dma_buf) {
            let mut decimator = PdmDecimator::new();
            let mut rem_len = 0usize;
            let mut pcm_fill = 0usize;
            // Discard initial ~20 ms PDM mic power-up settling clocks
            let mut warmup_bytes_left: usize = 2560;

            'rec: loop {
                if let Some(next_cmd) = poll_interrupt_cmd() {
                    deferred = next_cmd;
                    break 'rec;
                }
                if total_pcm_bytes >= max_pcm_bytes {
                    break 'rec;
                }

                let popped = match transfer.pop(&mut scratch.pdm_pop_buf).await {
                    Ok(n) if n > 0 => n,
                    Ok(_) => {
                        Timer::after(Duration::from_millis(1)).await;
                        continue;
                    }
                    Err(_) => break 'rec,
                };

                if warmup_bytes_left > 0 {
                    warmup_bytes_left = warmup_bytes_left.saturating_sub(popped);
                    continue;
                }

                let mut pos = 0usize;
                if rem_len > 0 {
                    let need = PDM_BYTES_PER_SAMPLE - rem_len;
                    if popped < need {
                        scratch.pdm_rem_buf[rem_len..rem_len + popped]
                            .copy_from_slice(&scratch.pdm_pop_buf[..popped]);
                        rem_len += popped;
                        continue;
                    }
                    scratch.pdm_rem_buf[rem_len..PDM_BYTES_PER_SAMPLE]
                        .copy_from_slice(&scratch.pdm_pop_buf[..need]);
                    pos = need;
                    rem_len = 0;

                    let mut one = [0i16; 1];
                    let _ = decimator.decimate(&scratch.pdm_rem_buf, &mut one);
                    scratch.mono_pcm[pcm_fill] = one[0];
                    pcm_fill += 1;
                }

                while pos < popped {
                    if pcm_fill == scratch.mono_pcm.len() {
                        if !flush_pcm_sector(
                            &scratch.mono_pcm,
                            &mut scratch.wav_sector,
                            &audio_path,
                            &file_64,
                            &mut total_pcm_bytes,
                        )
                        .await
                        {
                            break 'rec;
                        }
                        pcm_fill = 0;
                        if total_pcm_bytes >= max_pcm_bytes {
                            break 'rec;
                        }
                    }

                    let avail_bytes = popped - pos;
                    if avail_bytes < PDM_BYTES_PER_SAMPLE {
                        scratch.pdm_rem_buf[..avail_bytes]
                            .copy_from_slice(&scratch.pdm_pop_buf[pos..popped]);
                        rem_len = avail_bytes;
                        break;
                    }

                    let room = scratch.mono_pcm.len() - pcm_fill;
                    let (used, written) = decimator.decimate(
                        &scratch.pdm_pop_buf[pos..popped],
                        &mut scratch.mono_pcm[pcm_fill..pcm_fill + room],
                    );
                    pos += used;
                    pcm_fill += written;
                }

                if pcm_fill == scratch.mono_pcm.len() {
                    if !flush_pcm_sector(
                        &scratch.mono_pcm,
                        &mut scratch.wav_sector,
                        &audio_path,
                        &file_64,
                        &mut total_pcm_bytes,
                    )
                    .await
                    {
                        break 'rec;
                    }
                    pcm_fill = 0;
                }
            }

            if pcm_fill > 0 {
                let bytes =
                    i16_slice_as_le_bytes(&scratch.mono_pcm[..pcm_fill], &mut scratch.wav_sector);
                let blen = bytes.len();
                if matches!(
                    webui_sd_rpc_write(
                        &scratch.wav_sector[..blen],
                        WebUiSdRequest::WriteChunk {
                            path: audio_path.clone(),
                            filename: file_64.clone(),
                            len: blen as u16,
                            truncate: false,
                        },
                    )
                    .await,
                    Some(WebUiSdResponse::Ok(true))
                ) {
                    total_pcm_bytes = total_pcm_bytes.saturating_add(blen as u32);
                }
            }
        }
    }

    audio.restore_display_idle();
    AUDIO_VU_PCT.store(0, Ordering::Release);
    AUDIO_BUSY.store(false, Ordering::Release);

    let final_hdr = build_wav_header(MIC_PCM_RATE_HZ, 1, 16, total_pcm_bytes);
    if matches!(
        webui_sd_rpc(WebUiSdRequest::PatchWavHeader {
            filename: short_name,
            header: final_hdr,
        })
        .await,
        Some(WebUiSdResponse::Ok(true))
    ) {
        let _ = APP_EVENTS.try_send(AppEvent::SavedFile("SAVED .WAV"));
    } else {
        let _ = APP_EVENTS.try_send(AppEvent::AudioStatus("WAV Patch Err"));
    }

    deferred
}

async fn flush_pcm_sector(
    mono_pcm: &[i16; 256],
    wav_sector: &mut [u8; 512],
    audio_path: &String<128>,
    file_64: &String<64>,
    total_pcm_bytes: &mut u32,
) -> bool {
    let vu = compute_vu_pct(mono_pcm);
    AUDIO_VU_PCT.store(vu, Ordering::Relaxed);
    let _ = i16_slice_as_le_bytes(mono_pcm, wav_sector);
    let ok = matches!(
        webui_sd_rpc_write(
            wav_sector,
            WebUiSdRequest::WriteChunk {
                path: audio_path.clone(),
                filename: file_64.clone(),
                len: 512,
                truncate: false,
            },
        )
        .await,
        Some(WebUiSdResponse::Ok(true))
    );
    if ok {
        *total_pcm_bytes = total_pcm_bytes.saturating_add(512);
        AUDIO_REC_SECS.store(*total_pcm_bytes / (MIC_PCM_RATE_HZ * 2), Ordering::Relaxed);
    }
    ok
}

async fn run_mic_spectrum(
    audio: &mut AudioResources,
    scratch: &mut AudioScratch,
) -> Option<AudioCommand> {
    {
        let mut snap = AUDIO_SPECTRUM_STAGING.lock().await;
        snap.reset();
    }
    AUDIO_VU_PCT.store(0, Ordering::Release);
    AUDIO_BUSY.store(true, Ordering::Release);
    let _ = APP_EVENTS.try_send(AppEvent::AudioSpectrumUpdated);

    let mut deferred: Option<AudioCommand> = None;

    {
        scratch.dma_buf.fill(0xAA);
        // Input-only I2S0 PDM RX on GPIO39 (CLK) / GPIO42 (DIN); never drives GPIO40 (TFT_RST),
        // so ST7789 display updates on Core 1 run concurrently without mux contention.
        let i2s = I2s::new(
            audio.i2s0.reborrow(),
            Standard::Philips,
            DataFormat::Data16Channel16,
            Rate::from_hz(PDM_I2S_FRAME_RATE_HZ),
            audio.dma_ch1.reborrow(),
        )
        .into_async();

        let i2s_rx = i2s
            .i2s_rx
            .with_bclk(audio.mclk_mic_clk.reborrow())
            .with_din(audio.mic_data.reborrow())
            // SAFETY: `audio_task` is the sole owner of `I2S0`/`DMA_CH1` RX descriptors, and no
            // concurrent I2S RX transfer is active while building this channel.
            .build(unsafe { rx_descriptors_exclusive() });

        if let Ok(mut transfer) = i2s_rx.read_dma_circular_async(&mut scratch.dma_buf) {
            let mut decimator = PdmDecimator::new();
            let mut rem_len = 0usize;
            let mut pcm_fill = 0usize;
            // Discard initial ~20 ms PDM mic power-up settling clocks.
            let mut warmup_bytes_left: usize = 2560;
            let mut last_ui_update = Instant::now();
            const UI_UPDATE_INTERVAL: Duration = Duration::from_millis(55);

            'spec: loop {
                if let Some(next_cmd) = poll_interrupt_cmd() {
                    deferred = next_cmd;
                    break 'spec;
                }

                let popped = match transfer.pop(&mut scratch.pdm_pop_buf).await {
                    Ok(n) if n > 0 => n,
                    Ok(_) => {
                        Timer::after(Duration::from_millis(1)).await;
                        continue;
                    }
                    Err(_) => break 'spec,
                };

                if warmup_bytes_left > 0 {
                    warmup_bytes_left = warmup_bytes_left.saturating_sub(popped);
                    continue;
                }

                let mut pos = 0usize;
                if rem_len > 0 {
                    let need = PDM_BYTES_PER_SAMPLE - rem_len;
                    if popped < need {
                        scratch.pdm_rem_buf[rem_len..rem_len + popped]
                            .copy_from_slice(&scratch.pdm_pop_buf[..popped]);
                        rem_len += popped;
                        continue;
                    }
                    scratch.pdm_rem_buf[rem_len..PDM_BYTES_PER_SAMPLE]
                        .copy_from_slice(&scratch.pdm_pop_buf[..need]);
                    pos = need;
                    rem_len = 0;

                    let mut one = [0i16; 1];
                    let _ = decimator.decimate(&scratch.pdm_rem_buf, &mut one);
                    scratch.mono_pcm[pcm_fill] = one[0];
                    pcm_fill += 1;
                }

                while pos < popped {
                    if pcm_fill >= FFT_SIZE {
                        if last_ui_update.elapsed() >= UI_UPDATE_INTERVAL {
                            let vu = {
                                let mut snap = AUDIO_SPECTRUM_STAGING.lock().await;
                                snap.process_pcm_frame(
                                    &scratch.mono_pcm[..FFT_SIZE],
                                    MIC_PCM_RATE_HZ,
                                );
                                snap.vu_pct
                            };
                            AUDIO_VU_PCT.store(vu, Ordering::Relaxed);
                            last_ui_update = Instant::now();
                            let _ = APP_EVENTS.try_send(AppEvent::AudioSpectrumUpdated);
                        }
                        pcm_fill = 0;
                    }

                    let avail_bytes = popped - pos;
                    if avail_bytes < PDM_BYTES_PER_SAMPLE {
                        scratch.pdm_rem_buf[..avail_bytes]
                            .copy_from_slice(&scratch.pdm_pop_buf[pos..popped]);
                        rem_len = avail_bytes;
                        break;
                    }

                    let room = FFT_SIZE - pcm_fill;
                    let (used, written) = decimator.decimate(
                        &scratch.pdm_pop_buf[pos..popped],
                        &mut scratch.mono_pcm[pcm_fill..pcm_fill + room],
                    );
                    pos += used;
                    pcm_fill += written;
                }
            }
        }
    }

    audio.restore_display_idle();
    AUDIO_VU_PCT.store(0, Ordering::Release);
    AUDIO_BUSY.store(false, Ordering::Release);
    deferred
}
