//! Drawing covers on the GPU: blur, solid and pixelate, each over exactly
//! its rect. CPU reference: `veil_core::compose`.

use windows::Win32::Graphics::Direct3D11::ID3D11ShaderResourceView;

use veil_core::Rect;
use veil_core::compose::pixel;

use super::device::Gpu;
use super::gfx::{Gfx, Params, Target};
use crate::CaptureError;
use crate::style::{CoverStyle, CoverStyles, downsampled_size, in_draw_order};
use crate::temporal::Cover;

/// The textures covers are drawn with, kept between frames.
#[derive(Default)]
pub struct CoverPainter {
    /// Blur's downsample chain, for a frame of `size`.
    blur: Option<([Target; 3], (u32, u32))>,
    /// Pixelate: the block grid (one texel per block) and the cover's mean.
    pixel: Option<[Target; 2]>,
}

impl CoverPainter {
    /// Draw every cover in its type's style, weakest style first so the
    /// strongest wins where covers overlap ([`in_draw_order`]).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_all(
        &mut self,
        gpu: &Gpu,
        gfx: &Gfx,
        src: &ID3D11ShaderResourceView,
        comp: &Target,
        size: (u32, u32),
        covers: &[Cover],
        styles: &CoverStyles,
        key: u64,
    ) -> Result<(), CaptureError> {
        for (c, style) in in_draw_order(covers, styles) {
            self.draw(gpu, gfx, src, comp, size, c.rect, style, key)?;
        }
        Ok(())
    }

    /// Draw one cover of `style` over `r` (source pixels, clipped to the
    /// frame) of `comp`, reading the frame `src` of `size`. `key` seeds
    /// pixelate's dither and texture.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        gfx: &Gfx,
        src: &ID3D11ShaderResourceView,
        comp: &Target,
        size: (u32, u32),
        r: Rect,
        style: CoverStyle,
        key: u64,
    ) -> Result<(), CaptureError> {
        let r = r.intersect(&Rect::new(0, 0, size.0 as i32, size.1 as i32));
        if r.is_empty() {
            return Ok(());
        }
        match style {
            CoverStyle::Solid(c) => gfx.draw(
                gpu,
                &comp.rtv,
                r,
                &gfx.shaders.solid,
                None,
                &Params {
                    f0: c,
                    ..Default::default()
                },
            ),
            CoverStyle::Blur { stage2, sigma } => {
                self.blur(gpu, gfx, src, comp, size, r, stage2, sigma)
            }
            CoverStyle::Pixelate { strength } => {
                self.pixelate(gpu, gfx, src, comp, size.1, r, strength, key)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn blur(
        &mut self,
        gpu: &Gpu,
        gfx: &Gfx,
        src: &ID3D11ShaderResourceView,
        comp: &Target,
        size: (u32, u32),
        r: Rect,
        stage2: u32,
        sigma: f32,
    ) -> Result<(), CaptureError> {
        if self.blur.as_ref().is_none_or(|(_, s)| *s != size) {
            gfx.unbind(gpu);
            let (aw, ah) = downsampled_size(size.0, size.1, 4);
            let (bw, bh) = downsampled_size(aw, ah, 2);
            self.blur = Some((
                [
                    Target::new(gpu, aw, ah, false)?,
                    Target::new(gpu, bw, bh, false)?,
                    Target::new(gpu, bw, bh, false)?,
                ],
                size,
            ));
        }
        let Some(([a, b, c], _)) = &self.blur else {
            return Err(CaptureError::Device("blur textures missing".into()));
        };
        let (aw, ah) = downsampled_size(r.w as u32, r.h as u32, 4);
        gfx.draw(
            gpu,
            &a.rtv,
            Rect::new(0, 0, aw as i32, ah as i32),
            &gfx.shaders.downsample,
            Some(src),
            &Params {
                i0: [r.x, r.y, r.w, r.h],
                i1: [4, 0, 0, 0],
                ..Default::default()
            },
        )?;
        let (bw, bh) = downsampled_size(aw, ah, stage2);
        let small = Rect::new(0, 0, bw as i32, bh as i32);
        gfx.draw(
            gpu,
            &b.rtv,
            small,
            &gfx.shaders.downsample,
            Some(&a.srv),
            &Params {
                i0: [0, 0, aw as i32, ah as i32],
                i1: [stage2 as i32, 0, 0, 0],
                ..Default::default()
            },
        )?;
        for (dst, srcv, dir) in [(c, &b.srv, [1.0, 0.0]), (b, &c.srv, [0.0, 1.0])] {
            gfx.draw(
                gpu,
                &dst.rtv,
                small,
                &gfx.shaders.blur,
                Some(srcv),
                &Params {
                    i0: [bw as i32, bh as i32, 0, 0],
                    f0: [dir[0], dir[1], sigma, 0.0],
                    ..Default::default()
                },
            )?;
        }
        gfx.draw(
            gpu,
            &comp.rtv,
            r,
            &gfx.shaders.upsample,
            Some(&b.srv),
            &Params {
                i0: [r.x, r.y, bw as i32, bh as i32],
                i1: [0, 0, 0, 0],
                f0: [(4 * stage2) as f32, 0.0, b.w as f32, b.h as f32],
                ..Default::default()
            },
        )
    }

    /// `veil_core::compose::pixel::pixelate`, in three passes: block
    /// averages into the grid, their mean into one texel, then every pixel
    /// of the cover from its block, its neighbours and the mean.
    #[allow(clippy::too_many_arguments)]
    fn pixelate(
        &mut self,
        gpu: &Gpu,
        gfx: &Gfx,
        src: &ID3D11ShaderResourceView,
        comp: &Target,
        source_h: u32,
        r: Rect,
        strength: u8,
        key: u64,
    ) -> Result<(), CaptureError> {
        if self.pixel.is_none() {
            self.pixel = Some([
                Target::new(gpu, pixel::MAX_COLS as u32, pixel::MAX_ROWS as u32, false)?,
                Target::new(gpu, 1, 1, false)?,
            ]);
        }
        let Some([grid_t, mean_t]) = &self.pixel else {
            return Err(CaptureError::Device("pixelate textures missing".into()));
        };
        let g = pixel::grid(r.w, r.h, strength, source_h);
        let seed = pixel::seed(key, r.w, r.h);
        let p = Params {
            i0: [r.x, r.y, r.w, r.h],
            i1: [g.cols, g.rows, seed as i32, 0],
            f0: [
                pixel::STEP,
                pixel::DEAD_ZONE,
                pixel::TEXTURE,
                pixel::dither(key),
            ],
            ..Default::default()
        };
        gfx.draw(
            gpu,
            &grid_t.rtv,
            Rect::new(0, 0, g.cols, g.rows),
            &gfx.shaders.pix_avg,
            Some(src),
            &p,
        )?;
        gfx.draw(
            gpu,
            &mean_t.rtv,
            Rect::new(0, 0, 1, 1),
            &gfx.shaders.pix_mean,
            Some(&grid_t.srv),
            &p,
        )?;
        gfx.draw_with(
            gpu,
            &comp.rtv,
            r,
            &gfx.shaders.pix_out,
            [Some(&grid_t.srv), Some(&mean_t.srv)],
            &p,
        )
    }
}

#[cfg(test)]
mod tests;
