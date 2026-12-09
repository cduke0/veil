//! GPU tile change detection.
//!
//! A compute shader compares the new frame with the previous kept frame, one
//! thread group per 64x64 tile, and writes the number of changed pixels per
//! tile, how many pixels of detail came to rest in it (see
//! [`crate::still`]; the shader keeps every pixel's count of still
//! comparisons on the GPU, half a byte a pixel), plus the frame's motion
//! signatures (one per 64-pixel row and column segment, see
//! [`crate::motion`]). Only that buffer (520 bytes per tile, ~265 KB at
//! 1080p) is read back, through a small pool of staging buffers so the CPU
//! rarely waits.

use std::collections::VecDeque;

use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_UNORDERED_ACCESS, D3D11_BUFFER_DESC, D3D11_CPU_ACCESS_READ,
    D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_RESOURCE_MISC_BUFFER_STRUCTURED, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, ID3D11Buffer,
    ID3D11ShaderResourceView, ID3D11UnorderedAccessView,
};
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_WAS_STILL_DRAWING;

use veil_core::scene::FrameId;

use super::device::{Gpu, dev_err};
use super::gfx::{Gfx, Params};
use crate::CaptureError;
use crate::motion::Sigs;
use crate::still::fresh_tiles;
use crate::tiles::TileGrid;

const STAGING_POOL: usize = 8;

/// Changed tiles of one frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffResult {
    pub frame: FrameId,
    /// The frame it was compared with.
    pub prev: FrameId,
    pub changed: Vec<usize>,
    /// How many pixels changed in each of `changed`'s tiles.
    pub counts: Vec<u32>,
    /// Tiles, changed or not, with fresh still detail: something new came
    /// to rest in them ([`crate::still`]).
    pub fresh: Vec<usize>,
    /// The frame's motion signatures.
    pub sigs: Sigs,
}

pub struct TileDiff {
    grid: TileGrid,
    uav: ID3D11UnorderedAccessView,
    out: ID3D11Buffer,
    /// Every pixel's count of still comparisons (see the shader).
    still: ID3D11UnorderedAccessView,
    staging: Vec<ID3D11Buffer>,
    free: Vec<usize>,
    /// (frame, prev, staging slot)
    pending: VecDeque<(FrameId, FrameId, usize)>,
}

fn buffer(gpu: &Gpu, bytes: u32, staging: bool) -> Result<ID3D11Buffer, CaptureError> {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: bytes,
        Usage: if staging {
            D3D11_USAGE_STAGING
        } else {
            D3D11_USAGE_DEFAULT
        },
        BindFlags: if staging {
            0
        } else {
            D3D11_BIND_UNORDERED_ACCESS.0 as u32
        },
        CPUAccessFlags: if staging {
            D3D11_CPU_ACCESS_READ.0 as u32
        } else {
            0
        },
        MiscFlags: D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32,
        StructureByteStride: 4,
    };
    let mut b = None;
    unsafe { gpu.device.CreateBuffer(&desc, None, Some(&mut b)) }
        .map_err(|e| dev_err("tile buffer", e))?;
    b.ok_or_else(|| CaptureError::Device("tile buffer".into()))
}

impl TileDiff {
    /// Elements in the output buffer: changed pixels and pixels of detail
    /// that came to rest per tile, then row and column signatures.
    fn elements(grid: &TileGrid) -> usize {
        2 * grid.len() + 2 * Sigs::buffer_len(grid)
    }

    /// Elements in the still buffer: two per 4x4 block of pixels.
    fn still_elements(grid: &TileGrid) -> usize {
        grid.len() * 16 * 16 * 2
    }

    pub fn new(gpu: &Gpu, grid: TileGrid) -> Result<Self, CaptureError> {
        let bytes = (Self::elements(&grid).max(1) * 4) as u32;
        let out = buffer(gpu, bytes, false)?;
        let mut uav = None;
        unsafe {
            gpu.device
                .CreateUnorderedAccessView(&out, None, Some(&mut uav))
        }
        .map_err(|e| dev_err("tile UAV", e))?;
        let still_buf = buffer(gpu, (Self::still_elements(&grid).max(1) * 4) as u32, false)?;
        let mut still = None;
        unsafe {
            gpu.device
                .CreateUnorderedAccessView(&still_buf, None, Some(&mut still))
        }
        .map_err(|e| dev_err("still UAV", e))?;
        let still = still.ok_or_else(|| CaptureError::Device("still UAV".into()))?;
        // Every pixel starts as just changed.
        unsafe { gpu.context.ClearUnorderedAccessViewUint(&still, &[0; 4]) };
        let staging = (0..STAGING_POOL)
            .map(|_| buffer(gpu, bytes, true))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            grid,
            uav: uav.ok_or_else(|| CaptureError::Device("tile UAV".into()))?,
            out,
            still,
            free: (0..staging.len()).rev().collect(),
            staging,
            pending: VecDeque::new(),
        })
    }

    /// Newest frame whose diff is still in flight.
    pub fn newest_pending(&self) -> Option<FrameId> {
        self.pending.back().map(|(f, _, _)| *f)
    }

    /// Compare `cur` with `prev` for `frame`. May have to finish older
    /// readbacks first (returned) when every staging buffer is in flight.
    pub fn dispatch(
        &mut self,
        gpu: &Gpu,
        gfx: &Gfx,
        cur: &ID3D11ShaderResourceView,
        prev: &ID3D11ShaderResourceView,
        frame: FrameId,
        prev_frame: FrameId,
    ) -> Result<Vec<DiffResult>, CaptureError> {
        let mut done = Vec::new();
        if self.free.is_empty()
            && let Some(r) = self.resolve_front(gpu, true)?
        {
            done.push(r);
        }
        let Some(slot) = self.free.pop() else {
            return Err(CaptureError::Device("tile diff staging exhausted".into()));
        };
        let p = Params {
            i0: [
                self.grid.width as i32,
                self.grid.height as i32,
                self.grid.cols as i32,
                self.grid.rows as i32,
            ],
            ..Default::default()
        };
        gfx.set_params(gpu, &p)?;
        let ctx = &gpu.context;
        unsafe {
            gfx.unbind(gpu);
            ctx.CSSetShader(&gfx.shaders.tile_diff, None);
            ctx.CSSetConstantBuffers(0, Some(&[Some(gfx.constant_buffer().clone())]));
            ctx.CSSetShaderResources(0, Some(&[Some(cur.clone()), Some(prev.clone())]));
            let uavs = [Some(self.uav.clone()), Some(self.still.clone())];
            ctx.CSSetUnorderedAccessViews(0, 2, Some(uavs.as_ptr()), None);
            ctx.Dispatch(self.grid.cols, self.grid.rows, 1);
            let none: [Option<ID3D11UnorderedAccessView>; 2] = [None, None];
            ctx.CSSetUnorderedAccessViews(0, 2, Some(none.as_ptr()), None);
            ctx.CSSetShaderResources(0, Some(&[None, None]));
            ctx.CopyResource(&self.staging[slot], &self.out);
        }
        self.pending.push_back((frame, prev_frame, slot));
        Ok(done)
    }

    /// Collect finished diffs. Diffs for frames `<= wait_through` are waited
    /// for; newer ones are only taken if the GPU is already done.
    pub fn poll(
        &mut self,
        gpu: &Gpu,
        wait_through: Option<FrameId>,
    ) -> Result<Vec<DiffResult>, CaptureError> {
        let mut done = Vec::new();
        while let Some(&(frame, _, _)) = self.pending.front() {
            let wait = wait_through.is_some_and(|w| frame <= w);
            match self.resolve_front(gpu, wait)? {
                Some(r) => done.push(r),
                None => break,
            }
        }
        Ok(done)
    }

    fn resolve_front(&mut self, gpu: &Gpu, wait: bool) -> Result<Option<DiffResult>, CaptureError> {
        let Some(&(frame, prev, slot)) = self.pending.front() else {
            return Ok(None);
        };
        let buf = &self.staging[slot];
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        let flags = if wait {
            0
        } else {
            D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32
        };
        match unsafe {
            gpu.context
                .Map(buf, 0, D3D11_MAP_READ, flags, Some(&mut map))
        } {
            Ok(()) => {}
            Err(e) if !wait && e.code() == DXGI_ERROR_WAS_STILL_DRAWING => return Ok(None),
            Err(e) => return Err(dev_err("map tile diff", e)),
        }
        let n = self.grid.len();
        let s = Sigs::buffer_len(&self.grid);
        let all = unsafe {
            std::slice::from_raw_parts(map.pData as *const u32, Self::elements(&self.grid))
        };
        let mut changed = Vec::new();
        let mut counts = Vec::new();
        for (i, c) in all[..n].iter().enumerate() {
            if *c != 0 {
                changed.push(i);
                counts.push(*c);
            }
        }
        let fresh = fresh_tiles(&all[n..2 * n]);
        let sigs = Sigs {
            rows: all[2 * n..2 * n + s].to_vec(),
            cols: all[2 * n + s..2 * n + 2 * s].to_vec(),
        };
        unsafe { gpu.context.Unmap(buf, 0) };
        self.pending.pop_front();
        self.free.push(slot);
        Ok(Some(DiffResult {
            frame,
            prev,
            changed,
            counts,
            fresh,
            sigs,
        }))
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D11::D3D11_BIND_SHADER_RESOURCE;

    use super::super::gfx::{srv, texture};
    use super::*;
    use crate::motion::{Cursors, estimate, mix};
    use veil_core::frame::CpuImage;

    fn upload(gpu: &Gpu, img: &CpuImage) -> ID3D11ShaderResourceView {
        let tex = texture(
            gpu,
            img.width,
            img.height,
            D3D11_BIND_SHADER_RESOURCE.0 as u32,
            D3D11_USAGE_DEFAULT,
            0,
        )
        .expect("texture");
        unsafe {
            gpu.context
                .UpdateSubresource(&tex, 0, None, img.data.as_ptr() as _, img.stride, 0)
        };
        srv(gpu, &tex).expect("srv")
    }

    /// Lines of coloured noise on a flat background, scrolled by `scroll`.
    fn page(w: u32, h: u32, scroll: i32) -> CpuImage {
        let mut img = CpuImage::filled(w, h, [250, 248, 245, 255]);
        for y in 0..h {
            let cy = y as i32 + scroll;
            if cy.rem_euclid(24) < 6 {
                continue;
            }
            for x in 0..w {
                let v = mix((cy as u32).wrapping_mul(0x9E37_79B9) ^ x);
                if v % 5 < 2 {
                    img.set_pixel(x, y, [v as u8, (v >> 8) as u8, (v >> 16) as u8, 255]);
                }
            }
        }
        img
    }

    #[test]
    #[ignore = "manual Windows integration test (GPU)"]
    fn gpu_signatures_match_the_cpu_reference() {
        let gpu = Gpu::new().expect("gpu");
        let gfx = Gfx::new(&gpu).expect("gfx");
        // Partial tiles on both edges.
        let (w, h) = (300, 210);
        let grid = TileGrid::new(w, h, 64);
        let (a, b) = (page(w, h, 0), page(w, h, 17));
        let mut diff = TileDiff::new(&gpu, grid).expect("diff");
        let (sa, sb) = (upload(&gpu, &a), upload(&gpu, &b));
        let mut done = diff.dispatch(&gpu, &gfx, &sb, &sa, 2, 1).expect("dispatch");
        done.extend(diff.poll(&gpu, Some(FrameId::MAX)).expect("poll"));
        assert_eq!(done.len(), 1);
        let r = &done[0];
        assert_eq!((r.frame, r.prev), (2, 1));
        assert!(
            r.sigs == Sigs::from_image(&b, &grid),
            "GPU and CPU signatures differ"
        );
        assert_eq!(r.changed.len(), grid.len());
        // And the GPU signatures find the scroll.
        let mut changed = crate::tiles::TileSet::new(grid.len());
        r.changed.iter().for_each(|&i| changed.insert(i));
        let m = estimate(
            &grid,
            &Sigs::from_image(&a, &grid),
            &r.sigs,
            &changed,
            Cursors::default(),
        )
        .expect("move");
        assert_eq!((m.dx, m.dy), (0, -17));
    }

    #[test]
    #[ignore = "manual Windows integration test (GPU)"]
    fn gpu_still_detail_matches_the_cpu_reference() {
        use crate::still::tests::{draw_text, moving};
        use crate::still::{StillMap, fresh_tiles};
        let gpu = Gpu::new().expect("gpu");
        let gfx = Gfx::new(&gpu).expect("gfx");
        // Partial tiles on both edges, text against the last column and row.
        let (w, h) = (300, 210);
        let grid = TileGrid::new(w, h, 64);
        let frames: Vec<CpuImage> = (0..12)
            .map(|f| {
                let mut img = moving(w, h, f);
                if f >= 2 {
                    draw_text(&mut img, 70, 20, 40);
                }
                if f >= 3 {
                    draw_text(&mut img, 262, 197, 38);
                }
                img
            })
            .collect();
        let views: Vec<_> = frames.iter().map(|f| upload(&gpu, f)).collect();
        let mut diff = TileDiff::new(&gpu, grid).expect("diff");
        let mut cpu = StillMap::new(w, h);
        let mut fresh_at = Vec::new();
        for k in 1..frames.len() {
            let mut done = diff
                .dispatch(
                    &gpu,
                    &gfx,
                    &views[k],
                    &views[k - 1],
                    k as FrameId,
                    k as FrameId - 1,
                )
                .expect("dispatch");
            done.extend(diff.poll(&gpu, Some(FrameId::MAX)).expect("poll"));
            assert_eq!(done.len(), 1);
            let want = fresh_tiles(&cpu.step(&frames[k], &frames[k - 1], &grid));
            assert_eq!(done[0].fresh, want, "comparison {k}");
            if !want.is_empty() {
                fresh_at.push((k, want));
            }
        }
        // Each line once, four comparisons after it showed.
        let corner = grid.index(grid.cols - 1, grid.rows - 1);
        assert_eq!(fresh_at, vec![(6, vec![1]), (7, vec![corner])]);
    }
}
