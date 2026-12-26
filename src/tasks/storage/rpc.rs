use super::ops::{
    SD_CHUNK_BYTES, SdSpiBus, is_sd_device_error, list_path_into_slot, mark_sd_unmounted, sd_step,
};
use crate::{
    storage::flipper_fs::StorageManager,
    sys::{
        bus::{
            MSC_SD_RESP, MscSdRequest, MscSdResponse, TaggedMscSdRequest, TaggedMscSdResponse,
            TaggedWebUiSdRequest, TaggedWebUiSdResponse, USB_MSC_ACTIVE, WEBUI_SD_RESP,
            WebUiSdRequest, WebUiSdResponse,
        },
        staging::{MSC_SECTOR_BUF, WEBUI_DIR_STAGING, WEBUI_SD_BUF, WEBUI_STREAM_BUF},
    },
};
use core::sync::atomic::Ordering;

#[inline(never)]
pub(super) async fn handle_msc_sd_req(
    storage: &mut StorageManager,
    spi_bus: SdSpiBus,
    tagged: TaggedMscSdRequest,
) {
    let req_id = tagged.req_id;
    if storage.has_active_stream() {
        let _ = sd_step(spi_bus, spi_bus.profile.data_khz, || {
            storage.close_stream()
        })
        .await;
    }
    let resp = match tagged.req {
        MscSdRequest::QueryBlocks => {
            let mut blocks = sd_step(spi_bus, spi_bus.profile.data_khz, || storage.block_count())
                .await
                .unwrap_or(0);
            if blocks == 0 {
                storage.mark_uninit();
                blocks = sd_step(spi_bus, spi_bus.profile.init_khz, || storage.block_count())
                    .await
                    .unwrap_or(0);
            }
            MscSdResponse::Blocks(blocks)
        }
        MscSdRequest::ReadSector { lba } => {
            let mut local = [0u8; 512];
            let mut ok = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.read_raw_sector(lba, &mut local)
            })
            .await
            .is_ok();
            if !ok {
                storage.mark_uninit();
                let _ = sd_step(spi_bus, spi_bus.profile.init_khz, || storage.block_count()).await;
                ok = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                    storage.read_raw_sector(lba, &mut local)
                })
                .await
                .is_ok();
            }
            if ok {
                let mut guard = MSC_SECTOR_BUF.lock().await;
                guard.copy_from_slice(&local);
            }
            MscSdResponse::Ok(ok)
        }
        MscSdRequest::WriteSector { lba } => {
            let mut local = [0u8; 512];
            {
                let guard = MSC_SECTOR_BUF.lock().await;
                local.copy_from_slice(&*guard);
            }
            let mut ok = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.write_raw_sector(lba, &local)
            })
            .await
            .is_ok();
            if !ok {
                storage.mark_uninit();
                let _ = sd_step(spi_bus, spi_bus.profile.init_khz, || storage.block_count()).await;
                ok = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                    storage.write_raw_sector(lba, &local)
                })
                .await
                .is_ok();
            }
            MscSdResponse::Ok(ok)
        }
    };
    MSC_SD_RESP.signal(TaggedMscSdResponse { req_id, resp });
}

#[inline(never)]
pub(super) async fn handle_webui_sd_req(
    storage: &mut StorageManager,
    spi_bus: SdSpiBus,
    tagged: TaggedWebUiSdRequest,
) {
    let req_id = tagged.req_id;
    if USB_MSC_ACTIVE.load(Ordering::Acquire) {
        let resp = match tagged.req {
            WebUiSdRequest::ListDir { .. } => WebUiSdResponse::DirListed { ok: false },
            WebUiSdRequest::FileLength { .. } => WebUiSdResponse::FileLength(None),
            WebUiSdRequest::OpenStreamRead { .. } => WebUiSdResponse::StreamOpened {
                size: 0,
                ok: false,
            },
            WebUiSdRequest::ReadChunk { .. } | WebUiSdRequest::ReadStreamChunk { .. } => {
                WebUiSdResponse::ChunkRead {
                    len: 0,
                    eof: true,
                    ok: false,
                }
            }
            WebUiSdRequest::NextAudioSeq | WebUiSdRequest::NextGpsSeq => WebUiSdResponse::Seq(0),
            WebUiSdRequest::WriteChunk { .. }
            | WebUiSdRequest::DeleteEntry { .. }
            | WebUiSdRequest::PatchWavHeader { .. }
            | WebUiSdRequest::OpenStreamWrite { .. }
            | WebUiSdRequest::WriteStreamChunk { .. }
            | WebUiSdRequest::CloseStream => WebUiSdResponse::Ok(false),
        };
        WEBUI_SD_RESP.signal(TaggedWebUiSdResponse { req_id, resp });
        return;
    }
    if !matches!(
        tagged.req,
        WebUiSdRequest::OpenStreamRead { .. }
            | WebUiSdRequest::ReadStreamChunk { .. }
            | WebUiSdRequest::OpenStreamWrite { .. }
            | WebUiSdRequest::WriteStreamChunk { .. }
            | WebUiSdRequest::CloseStream
    ) && storage.has_active_stream()
    {
        let _ = sd_step(spi_bus, spi_bus.profile.data_khz, || {
            storage.close_stream()
        })
        .await;
    }
    let resp = match tagged.req {
        WebUiSdRequest::ListDir { path } => {
            let ok = list_path_into_slot(
                storage,
                spi_bus,
                &WEBUI_DIR_STAGING,
                path.as_str(),
                0,
                32,
                false,
            )
            .await;
            WebUiSdResponse::DirListed { ok }
        }
        WebUiSdRequest::FileLength { path, filename } => {
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.file_length_at_path(path.as_str(), filename.as_str())
            })
            .await;
            if let Err(ref e) = res
                && is_sd_device_error(e)
            {
                mark_sd_unmounted(storage).await;
            }
            WebUiSdResponse::FileLength(res.ok())
        }
        WebUiSdRequest::ReadChunk {
            path,
            filename,
            offset,
            max_len,
        } => {
            let mut local = [0u8; SD_CHUNK_BYTES];
            let want = (max_len as usize).min(SD_CHUNK_BYTES);
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.read_file_chunk_at_offset(
                    path.as_str(),
                    filename.as_str(),
                    offset,
                    &mut local[..want],
                )
            })
            .await;
            match res {
                Ok((n, eof)) => {
                    {
                        let mut guard = WEBUI_SD_BUF.lock().await;
                        guard[..n].copy_from_slice(&local[..n]);
                    }
                    WebUiSdResponse::ChunkRead {
                        len: n as u16,
                        eof,
                        ok: true,
                    }
                }
                Err(ref e) => {
                    if is_sd_device_error(e) {
                        mark_sd_unmounted(storage).await;
                    }
                    WebUiSdResponse::ChunkRead {
                        len: 0,
                        eof: true,
                        ok: false,
                    }
                }
            }
        }
        WebUiSdRequest::WriteChunk {
            path,
            filename,
            len,
            truncate,
        } => {
            let mut local = [0u8; SD_CHUNK_BYTES];
            let n = (len as usize).min(SD_CHUNK_BYTES);
            {
                let guard = WEBUI_SD_BUF.lock().await;
                local[..n].copy_from_slice(&guard[..n]);
            }
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.write_file_chunk_at_path(
                    path.as_str(),
                    filename.as_str(),
                    &local[..n],
                    truncate,
                )
            })
            .await;
            if let Err(ref e) = res
                && is_sd_device_error(e)
            {
                mark_sd_unmounted(storage).await;
            }
            WebUiSdResponse::Ok(res.is_ok())
        }
        WebUiSdRequest::OpenStreamRead { path, filename } => {
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.open_stream_read(path.as_str(), filename.as_str())
            })
            .await;
            match res {
                Ok(size) => WebUiSdResponse::StreamOpened { size, ok: true },
                Err(ref e) => {
                    if is_sd_device_error(e) {
                        mark_sd_unmounted(storage).await;
                    }
                    WebUiSdResponse::StreamOpened { size: 0, ok: false }
                }
            }
        }
        WebUiSdRequest::ReadStreamChunk { max_len } => {
            let mut guard = WEBUI_STREAM_BUF.lock().await;
            let Some(buf) = guard.as_deref_mut() else {
                drop(guard);
                WEBUI_SD_RESP.signal(TaggedWebUiSdResponse {
                    req_id,
                    resp: WebUiSdResponse::ChunkRead {
                        len: 0,
                        eof: true,
                        ok: false,
                    },
                });
                return;
            };
            let want = (max_len as usize).min(buf.len());
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.read_stream_chunk(&mut buf[..want])
            })
            .await;
            drop(guard);
            match res {
                Ok((n, eof)) => WebUiSdResponse::ChunkRead {
                    len: n as u16,
                    eof,
                    ok: true,
                },
                Err(ref e) => {
                    if is_sd_device_error(e) {
                        mark_sd_unmounted(storage).await;
                    }
                    WebUiSdResponse::ChunkRead {
                        len: 0,
                        eof: true,
                        ok: false,
                    }
                }
            }
        }
        WebUiSdRequest::OpenStreamWrite {
            path,
            filename,
            truncate,
        } => {
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.open_stream_write(path.as_str(), filename.as_str(), truncate)
            })
            .await;
            if let Err(ref e) = res
                && is_sd_device_error(e)
            {
                mark_sd_unmounted(storage).await;
            }
            WebUiSdResponse::Ok(res.is_ok())
        }
        WebUiSdRequest::WriteStreamChunk { len } => {
            let guard = WEBUI_STREAM_BUF.lock().await;
            let Some(buf) = guard.as_deref() else {
                drop(guard);
                WEBUI_SD_RESP.signal(TaggedWebUiSdResponse {
                    req_id,
                    resp: WebUiSdResponse::Ok(false),
                });
                return;
            };
            let n = (len as usize).min(buf.len());
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.write_stream_chunk(&buf[..n])
            })
            .await;
            drop(guard);
            if let Err(ref e) = res
                && is_sd_device_error(e)
            {
                mark_sd_unmounted(storage).await;
            }
            WebUiSdResponse::Ok(res.is_ok())
        }
        WebUiSdRequest::CloseStream => {
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.close_stream()
            })
            .await;
            if let Err(ref e) = res
                && is_sd_device_error(e)
            {
                mark_sd_unmounted(storage).await;
            }
            WebUiSdResponse::Ok(res.is_ok())
        }
        WebUiSdRequest::DeleteEntry { path, filename } => {
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.delete_entry(path.as_str(), filename.as_str())
            })
            .await;
            if let Err(ref e) = res
                && is_sd_device_error(e)
            {
                mark_sd_unmounted(storage).await;
            }
            WebUiSdResponse::Ok(res.is_ok())
        }
        WebUiSdRequest::NextAudioSeq => {
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.ensure_audio_dir_and_next_seq()
            })
            .await;
            match res {
                Ok(seq) => WebUiSdResponse::Seq(seq),
                Err(ref e) => {
                    if is_sd_device_error(e) {
                        mark_sd_unmounted(storage).await;
                    }
                    WebUiSdResponse::Seq(0)
                }
            }
        }
        WebUiSdRequest::NextGpsSeq => {
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.ensure_gps_dir_and_next_seq()
            })
            .await;
            match res {
                Ok(seq) => WebUiSdResponse::Seq(seq),
                Err(ref e) => {
                    if is_sd_device_error(e) {
                        mark_sd_unmounted(storage).await;
                    }
                    WebUiSdResponse::Seq(0)
                }
            }
        }
        WebUiSdRequest::PatchWavHeader { filename, header } => {
            let res = sd_step(spi_bus, spi_bus.profile.data_khz, || {
                storage.patch_file_header_at_path("/ether/audio", filename.as_str(), &header)
            })
            .await;
            if let Err(ref e) = res
                && is_sd_device_error(e)
            {
                mark_sd_unmounted(storage).await;
            }
            WebUiSdResponse::Ok(res.is_ok())
        }
    };
    WEBUI_SD_RESP.signal(TaggedWebUiSdResponse { req_id, resp });
}
