//! Asynchronous readback of changed areas for OCR.
//!
//! One area per send (see `analysis.rs`): copied on the GPU into a staging
//! texture, mapped on a later loop iteration when the copy has finished, then
//! turned into a `CpuImage`. Never a full-frame copy per frame: sends are
//! paced by the analysis channel (capacity 1), i.e. by how fast OCR runs.

use std::sync::Arc;

use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_USAGE_STAGING, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_WAS_STILL_DRAWING;

use veil_core::frame::{AnalysisFrame, CpuImage};
use veil_core::scene::FrameId;

use super::device::{Gpu, dev_err};
use super::gfx::texture;
use crate::CaptureError;
use crate::analysis::Batch;
use crate::coords::SourceMapping;

struct Pending {
    frame: FrameId,
    captured_ms: u64,
    batch: Batch,
    mapping: SourceMapping,
}

#[derive(Default)]
pub struct Readback {
    staging: Option<(ID3D11Texture2D, u32, u32)>,
    pending: Option<Pending>,
}

/// A finished readback, ready to send.
pub struct Ready {
    pub frame: AnalysisFrame,
    pub batch: Batch,
}

impl Readback {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    /// Drop any in-flight readback (source switch). Returns its batch so the
    /// tiles can be re-queued if needed.
    pub fn cancel(&mut self) -> Option<Batch> {
        self.pending.take().map(|p| p.batch)
    }

    /// Queue the copy of `batch.area` of `src` (a ring slot of `frame`).
    pub fn issue(
        &mut self,
        gpu: &Gpu,
        src: &ID3D11Texture2D,
        frame: FrameId,
        captured_ms: u64,
        batch: Batch,
        mapping: SourceMapping,
    ) -> Result<(), CaptureError> {
        let a = batch.area;
        if a.is_empty() || a.x < 0 || a.y < 0 {
            return Ok(());
        }
        let (w, h) = (a.w as u32, a.h as u32);
        let fits = self
            .staging
            .as_ref()
            .is_some_and(|(_, sw, sh)| *sw >= w && *sh >= h);
        if !fits {
            let (sw, sh) = self
                .staging
                .as_ref()
                .map_or((w, h), |(_, sw, sh)| ((*sw).max(w), (*sh).max(h)));
            let tex = texture(
                gpu,
                sw,
                sh,
                0,
                D3D11_USAGE_STAGING,
                D3D11_CPU_ACCESS_READ.0 as u32,
            )?;
            self.staging = Some((tex, sw, sh));
        }
        let Some((staging, _, _)) = &self.staging else {
            return Ok(());
        };
        let b = D3D11_BOX {
            left: a.x as u32,
            top: a.y as u32,
            front: 0,
            right: a.right() as u32,
            bottom: a.bottom() as u32,
            back: 1,
        };
        unsafe {
            gpu.context
                .CopySubresourceRegion(staging, 0, 0, 0, 0, src, 0, Some(&b));
        }
        self.pending = Some(Pending {
            frame,
            captured_ms,
            batch,
            mapping,
        });
        Ok(())
    }

    /// The finished readback, if the GPU is done (or `wait` is set).
    pub fn poll(&mut self, gpu: &Gpu, wait: bool) -> Result<Option<Ready>, CaptureError> {
        let (Some(p), Some((staging, _, _))) = (&self.pending, &self.staging) else {
            return Ok(None);
        };
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        let flags = if wait {
            0
        } else {
            D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32
        };
        match unsafe {
            gpu.context
                .Map(staging, 0, D3D11_MAP_READ, flags, Some(&mut map))
        } {
            Ok(()) => {}
            Err(e) if !wait && e.code() == DXGI_ERROR_WAS_STILL_DRAWING => return Ok(None),
            Err(e) => {
                self.pending = None;
                return Err(dev_err("map analysis readback", e));
            }
        }
        let a = p.batch.area;
        let (w, h) = (a.w as u32, a.h as u32);
        let mut img = CpuImage::new(w, h);
        let row = (w * 4) as usize;
        unsafe {
            for y in 0..h as usize {
                let src = (map.pData as *const u8).add(y * map.RowPitch as usize);
                let dst = img.data.as_mut_ptr().add(y * img.stride as usize);
                std::ptr::copy_nonoverlapping(src, dst, row);
            }
            gpu.context.Unmap(staging, 0);
        }
        let Some(p) = self.pending.take() else {
            return Ok(None);
        };
        let area = p.mapping.local_to_desktop(&p.batch.area);
        let dirty = p
            .batch
            .dirty
            .iter()
            .map(|r| p.mapping.local_to_desktop(r).intersect(&area))
            .filter(|r| !r.is_empty())
            .collect();
        let paced = p
            .batch
            .paced
            .iter()
            .map(|r| p.mapping.local_to_desktop(r).intersect(&area))
            .filter(|r| !r.is_empty())
            .collect();
        Ok(Some(Ready {
            frame: AnalysisFrame {
                frame: p.frame,
                captured_ms: p.captured_ms,
                area,
                dirty,
                paced,
                image: Arc::new(img),
                kind: p.batch.kind,
            },
            batch: p.batch,
        }))
    }
}
