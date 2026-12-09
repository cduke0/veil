//! HLSL for the compositor and the tile change detector, compiled at
//! startup with D3DCompile (d3dcompiler_47.dll ships with Windows).

use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile};
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11ComputeShader, ID3D11Device, ID3D11PixelShader, ID3D11VertexShader,
};
use windows::core::PCSTR;

use crate::CaptureError;

/// Shared by every shader. Rust mirror: `compositor::Params`.
const COMMON: &str = r#"
cbuffer Params : register(b0) {
    int4 I0;
    int4 I1;
    float4 F0;
    float4 F1;
};
"#;

const GRAPHICS: &str = r#"
Texture2D<float4> Src : register(t0);
Texture2D<float4> Src2 : register(t1);
SamplerState Linear : register(s0);

struct VSOut {
    float4 pos : SV_Position;
    float2 uv : TEXCOORD0;
};

// One triangle covering the viewport; uv spans 0..1 over the viewport.
VSOut vs_fullscreen(uint id : SV_VertexID) {
    VSOut o;
    float2 uv = float2((id << 1) & 2, id & 2);
    o.pos = float4(uv * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    o.uv = uv;
    return o;
}

// Pixel-exact opaque copy. I0.xy: source offset.
float4 ps_copy(VSOut i) : SV_Target {
    int2 p = int2(i.pos.xy) + I0.xy;
    return float4(Src.Load(int3(p, 0)).rgb, 1.0);
}

// A premultiplied layer of the same size as the target, drawn with the
// "over" blend state (stream labels).
float4 ps_layer(VSOut i) : SV_Target {
    return Src.Load(int3(int2(i.pos.xy), 0));
}

// Scaled copy into a viewport. F0.xy: uv scale (used part of the texture).
float4 ps_blit(VSOut i) : SV_Target {
    float4 c = Src.SampleLevel(Linear, i.uv * F0.xy, 0);
    return float4(c.rgb, 1.0);
}

// Box downsample of a source rect by an integer factor.
// I0.xy: rect origin, I0.zw: rect size, I1.x: factor (1..8).
float4 ps_downsample(VSOut i) : SV_Target {
    int f = clamp(I1.x, 1, 8);
    int2 o = int2(i.pos.xy) * f;
    float4 acc = float4(0, 0, 0, 0);
    float n = 0.0;
    for (int y = 0; y < f; ++y) {
        for (int x = 0; x < f; ++x) {
            int2 p = o + int2(x, y);
            if (p.x < I0.z && p.y < I0.w) {
                acc += Src.Load(int3(I0.xy + p, 0));
                n += 1.0;
            }
        }
    }
    return n > 0.0 ? acc / n : float4(0, 0, 0, 1);
}

// Separable Gaussian on a small image. I0.xy: valid size, F0.xy: direction, F0.z: sigma.
float4 ps_blur(VSOut i) : SV_Target {
    int2 p = int2(i.pos.xy);
    int2 dir = int2(F0.xy);
    float s = max(F0.z, 0.1);
    float4 acc = float4(0, 0, 0, 0);
    float wsum = 0.0;
    [unroll] for (int k = -6; k <= 6; ++k) {
        int2 q = clamp(p + dir * k, int2(0, 0), I0.xy - 1);
        float w = exp(-(float)(k * k) / (2.0 * s * s));
        acc += Src.Load(int3(q, 0)) * w;
        wsum += w;
    }
    return acc / wsum;
}

// Stretch a downsampled image back over the cover rect, bilinearly.
// I0.xy: rect origin (target px), I0.zw: valid downsampled size,
// F0.x: factor, F0.zw: scratch texture size.
float4 ps_upsample(VSOut i) : SV_Target {
    float2 local = i.pos.xy - float2(I0.xy);
    float f = max(F0.x, 1.0);
    float2 t = clamp(local / f, float2(0.5, 0.5), float2(I0.zw) - 0.5);
    float4 c = Src.SampleLevel(Linear, t / F0.zw, 0);
    return float4(c.rgb, 1.0);
}

// F0.rgb: colour.
float4 ps_solid(VSOut i) : SV_Target {
    return float4(F0.rgb, 1.0);
}

// ---- Pixelate. CPU reference: veil_core::compose::pixel (same steps, same
// rounding). I0: cover rect (x, y, w, h) in source px; I1.xy: grid columns
// and rows.

uint3 pix_level(float4 c) {
    return (uint3)round(saturate(c.rgb) * 255.0);
}

// Start of block k of n along len pixels.
int pix_at(int k, int n, int len) {
    return (int)(((uint)k * (uint)len) / (uint)max(n, 1));
}

// The block holding pixel x.
int pix_block(int x, int n, int len) {
    return clamp(((x + 1) * n - 1) / max(len, 1), 0, n - 1);
}

uint pix_hash(uint x) {
    x ^= x >> 16;
    x *= 0x7feb352du;
    x ^= x >> 15;
    x *= 0x846ca68bu;
    x ^= x >> 16;
    return x;
}

// Keyed noise in [-0.5, 0.5), 16 bits.
float pix_noise(uint seed, uint n) {
    uint h = pix_hash(seed ^ (n * 0x27D4EB2Fu));
    return (float)(h >> 16) / 65536.0 - 0.5;
}

// One texel per block: the block's average, whole levels rounded half up.
float4 ps_pix_avg(VSOut i) : SV_Target {
    int2 b = int2(i.pos.xy);
    int x0 = pix_at(b.x, I1.x, I0.z);
    int x1 = pix_at(b.x + 1, I1.x, I0.z);
    int y0 = pix_at(b.y, I1.y, I0.w);
    int y1 = pix_at(b.y + 1, I1.y, I0.w);
    uint3 sum = uint3(0, 0, 0);
    [loop] for (int y = y0; y < y1; ++y) {
        [loop] for (int x = x0; x < x1; ++x) {
            sum += pix_level(Src.Load(int3(I0.xy + int2(x, y), 0)));
        }
    }
    uint n = (uint)max((x1 - x0) * (y1 - y0), 1);
    uint3 avg = (2 * sum + n) / (2 * n);
    return float4((float3)avg / 255.0, 1.0);
}

// One texel: the plain mean of the block averages (Src), rounded half up.
float4 ps_pix_mean(VSOut i) : SV_Target {
    uint3 sum = uint3(0, 0, 0);
    [loop] for (int y = 0; y < I1.y; ++y) {
        [loop] for (int x = 0; x < I1.x; ++x) {
            sum += pix_level(Src.Load(int3(x, y, 0)));
        }
    }
    uint n = (uint)max(I1.x * I1.y, 1);
    uint3 m = (2 * sum + n) / (2 * n);
    return float4((float3)m / 255.0, 1.0);
}

float3 pix_avg(int x, int y) {
    return (float3)pix_level(Src.Load(int3(clamp(x, 0, I1.x - 1), clamp(y, 0, I1.y - 1), 0)));
}

float3 pix_across(int x, int y) {
    return (pix_avg(x - 1, y) + 2.0 * pix_avg(x, y) + pix_avg(x + 1, y)) / 4.0;
}

// Over the cover rect: Src = block averages, Src2 = the mean. I1.z: the
// cover's noise seed (bits); F0: level step, dead zone, texture amplitude.
float4 ps_pix_out(VSOut i) : SV_Target {
    int2 local = int2(i.pos.xy) - I0.xy;
    int bx = pix_block(local.x, I1.x, I0.z);
    int by = pix_block(local.y, I1.y, I0.w);
    float3 mixed = (pix_across(bx, by - 1) + 2.0 * pix_across(bx, by) + pix_across(bx, by + 1)) / 4.0;
    float3 mean = (float3)pix_level(Src2.Load(int3(0, 0, 0)));
    uint seed = asuint(I1.z);
    float lv = F0.x;
    float dither = F0.w;
    float tex = pix_noise(seed, 1u + (uint)(by * I1.x + bx)) * 2.0 * F0.z;
    float3 d = abs(mixed - mean);
    float3 base = max(d.r, max(d.g, d.b)) > F0.y ? mixed : mean;
    float3 level = lv * floor((base + dither) / lv + 0.5);
    float3 o = clamp(floor(level + tex + 0.5), 0.0, 255.0);
    return float4(o / 255.0, 1.0);
}
"#;

/// One thread group per 64x64 tile; 16x16 threads, 4x4 pixels each.
const TILE_DIFF: &str = r#"
Texture2D<float4> Cur : register(t0);
Texture2D<float4> Prev : register(t1);
RWStructuredBuffer<uint> Out : register(u0);
// Per 4x4 block of pixels (one thread), two words: how many comparisons in
// a row each pixel has held still, 4 bits a pixel. CPU reference:
// still::StillMap.
RWStructuredBuffer<uint> Still : register(u1);
groupshared uint gChanged;
groupshared uint gFresh;
// STILL_FRAMES, STILL_TOLERANCE, EDGE_CONTRAST and STILL_MAX come from
// still.rs (`still_defines`).

// Motion signatures; CPU reference: motion::Sigs::from_image.
uint mix32(uint h) {
    h ^= h >> 16;
    h *= 0x85EBCA6Bu;
    h ^= h >> 13;
    h *= 0xC2B2AE35u;
    h ^= h >> 16;
    return h;
}

uint pixel_value(int2 p) {
    uint3 u = (uint3)(Cur.Load(int3(p, 0)).rgb * 255.0 + 0.5);
    return u.r | (u.g << 8) | (u.b << 16);
}

uint3 rgb8(float3 c) {
    return (uint3)(c * 255.0 + 0.5);
}

uint luma8(uint3 u) {
    return (77u * u.r + 150u * u.g + 29u * u.b) >> 8;
}

// Luma of the pixel at `p`, or of the frame's last column or row past it.
uint luma_at(int2 p) {
    return luma8(rgb8(Cur.Load(int3(min(p, I0.xy - 1), 0)).rgb));
}

uint finish_sig(uint sum, bool flat) {
    return (mix32(sum + 0x632BE5ABu) & ~1u) | (flat ? 1u : 0u);
}

// One 64-pixel segment from `start` along `stepv`; `limit` pixels are inside
// the frame.
uint segment_sig(int2 start, int2 stepv, uint limit, uint key) {
    if (limit == 0) {
        return finish_sig(0, true);
    }
    uint first = pixel_value(start);
    uint sum = 0;
    bool flat = true;
    [loop] for (uint k = 0; k < limit; ++k) {
        uint v = pixel_value(start + stepv * (int)k);
        flat = flat && v == first;
        sum += mix32(v ^ ((k + 1) * key));
    }
    return finish_sig(sum, flat);
}

// I0.xy: frame size, I0.z: tile columns, I0.w: tile rows.
// Out: [changed pixels per tile][pixels of detail that came to rest per
// tile, with a step across | with a step down << 16][row signatures]
// [column signatures].
[numthreads(16, 16, 1)]
void cs_tile_diff(uint3 gid : SV_GroupID, uint3 gtid : SV_GroupThreadID, uint gi : SV_GroupIndex) {
    if (gi == 0) {
        gChanged = 0;
        gFresh = 0;
    }
    GroupMemoryBarrierWithGroupSync();
    uint tiles = (uint)I0.z * (uint)I0.w;
    int2 origin = int2(gid.xy) * 64;
    if (gi < 64) {
        // Row signature: tile column gid.x, pixel row origin.y + gi.
        int y = origin.y + (int)gi;
        uint limit = y < I0.y ? (uint)min(64, I0.x - origin.x) : 0;
        uint at = 2 * tiles + gid.x * ((uint)I0.w * 64) + gid.y * 64 + gi;
        Out[at] = segment_sig(int2(origin.x, y), int2(1, 0), limit, 0x9E3779B9u);
    } else if (gi < 128) {
        // Column signature: tile row gid.y, pixel column origin.x + gi - 64.
        int x = origin.x + (int)gi - 64;
        uint limit = x < I0.x ? (uint)min(64, I0.y - origin.y) : 0;
        uint at = 2 * tiles + tiles * 64 + gid.y * ((uint)I0.z * 64) + gid.x * 64 + (gi - 64);
        Out[at] = segment_sig(int2(x, origin.y), int2(0, 1), limit, 0x7F4A7C15u);
    }
    uint changed = 0;
    uint fresh = 0;
    int2 base = int2(gid.xy) * 64 + int2(gtid.xy) * 4;
    uint block = 2 * ((gid.y * 16 + gtid.y) * ((uint)I0.z * 16) + gid.x * 16 + gtid.x);
    uint runs[2] = { Still[block], Still[block + 1] };
    uint next[2] = { 0u, 0u };
    [unroll] for (int dy = 0; dy < 4; ++dy) {
        [unroll] for (int dx = 0; dx < 4; ++dx) {
            int2 p = base + int2(dx, dy);
            if (p.x < I0.x && p.y < I0.y) {
                float3 a = Cur.Load(int3(p, 0)).rgb;
                float3 b = Prev.Load(int3(p, 0)).rgb;
                if (any(a != b)) {
                    changed += 1;
                }
                uint3 ua = rgb8(a);
                uint3 ub = rgb8(b);
                uint3 d = max(ua, ub) - min(ua, ub);
                uint k = (uint)(dy * 4 + dx);
                uint shift = (k & 7u) * 4u;
                uint run = (runs[k >> 3] >> shift) & 15u;
                run = max(d.r, max(d.g, d.b)) <= STILL_TOLERANCE ? min(run + 1u, STILL_MAX) : 0u;
                next[k >> 3] |= run << shift;
                if (run == STILL_FRAMES) {
                    // Detail: a luma step to the next pixel across (low
                    // half) or down (high half), counted apart.
                    uint l = luma8(ua);
                    uint lr = luma_at(p + int2(1, 0));
                    uint ld = luma_at(p + int2(0, 1));
                    uint across = (max(l, lr) - min(l, lr)) >= EDGE_CONTRAST ? 1u : 0u;
                    uint down = (max(l, ld) - min(l, ld)) >= EDGE_CONTRAST ? 1u : 0u;
                    fresh += across | (down << 16);
                }
            }
        }
    }
    Still[block] = next[0];
    Still[block + 1] = next[1];
    if (changed > 0) {
        InterlockedAdd(gChanged, changed);
    }
    if (fresh > 0) {
        InterlockedAdd(gFresh, fresh);
    }
    GroupMemoryBarrierWithGroupSync();
    if (gi == 0) {
        uint tile = gid.y * (uint)I0.z + gid.x;
        Out[tile] = gChanged;
        Out[tiles + tile] = gFresh;
    }
}
"#;

/// The still detail parameters for the diff shader, from their one source.
fn still_defines() -> String {
    use crate::still::{EDGE_CONTRAST, STILL_FRAMES, STILL_MAX, STILL_TOLERANCE};
    [
        ("STILL_FRAMES", u32::from(STILL_FRAMES)),
        ("STILL_TOLERANCE", u32::from(STILL_TOLERANCE)),
        ("EDGE_CONTRAST", EDGE_CONTRAST),
        ("STILL_MAX", u32::from(STILL_MAX)),
    ]
    .iter()
    .map(|(name, v)| format!("#define {name} {v}u\n"))
    .collect()
}

fn compile(src: &str, entry: &str, target: &str) -> Result<Vec<u8>, CaptureError> {
    let full = format!("{COMMON}\n{src}");
    let entry_c = format!("{entry}\0");
    let target_c = format!("{target}\0");
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    let r = unsafe {
        D3DCompile(
            full.as_ptr() as *const _,
            full.len(),
            PCSTR::null(),
            None,
            None,
            PCSTR(entry_c.as_ptr()),
            PCSTR(target_c.as_ptr()),
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(e) = r {
        let msg = errors
            .map(|b| unsafe {
                let p = std::slice::from_raw_parts(
                    b.GetBufferPointer() as *const u8,
                    b.GetBufferSize(),
                );
                String::from_utf8_lossy(p).into_owned()
            })
            .unwrap_or_default();
        return Err(CaptureError::Device(format!(
            "shader {entry} failed to compile: {e} {msg}"
        )));
    }
    let blob = code.ok_or_else(|| CaptureError::Device(format!("shader {entry}: no bytecode")))?;
    Ok(unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize())
            .to_vec()
    })
}

pub struct Shaders {
    pub vs: ID3D11VertexShader,
    pub copy: ID3D11PixelShader,
    pub layer: ID3D11PixelShader,
    pub blit: ID3D11PixelShader,
    pub downsample: ID3D11PixelShader,
    pub blur: ID3D11PixelShader,
    pub upsample: ID3D11PixelShader,
    pub solid: ID3D11PixelShader,
    pub pix_avg: ID3D11PixelShader,
    pub pix_mean: ID3D11PixelShader,
    pub pix_out: ID3D11PixelShader,
    pub tile_diff: ID3D11ComputeShader,
}

fn ps(device: &ID3D11Device, entry: &str) -> Result<ID3D11PixelShader, CaptureError> {
    let code = compile(GRAPHICS, entry, "ps_5_0")?;
    let mut out = None;
    unsafe { device.CreatePixelShader(&code, None, Some(&mut out)) }
        .map_err(|e| CaptureError::Device(format!("CreatePixelShader {entry}: {e}")))?;
    out.ok_or_else(|| CaptureError::Device(format!("CreatePixelShader {entry}")))
}

impl Shaders {
    pub fn new(device: &ID3D11Device) -> Result<Self, CaptureError> {
        let vs_code = compile(GRAPHICS, "vs_fullscreen", "vs_5_0")?;
        let mut vs = None;
        unsafe { device.CreateVertexShader(&vs_code, None, Some(&mut vs)) }
            .map_err(|e| CaptureError::Device(format!("CreateVertexShader: {e}")))?;
        let tile_diff = format!("{}{TILE_DIFF}", still_defines());
        let cs_code = compile(&tile_diff, "cs_tile_diff", "cs_5_0")?;
        let mut cs = None;
        unsafe { device.CreateComputeShader(&cs_code, None, Some(&mut cs)) }
            .map_err(|e| CaptureError::Device(format!("CreateComputeShader: {e}")))?;
        Ok(Self {
            vs: vs.ok_or_else(|| CaptureError::Device("vertex shader".into()))?,
            copy: ps(device, "ps_copy")?,
            layer: ps(device, "ps_layer")?,
            blit: ps(device, "ps_blit")?,
            downsample: ps(device, "ps_downsample")?,
            blur: ps(device, "ps_blur")?,
            upsample: ps(device, "ps_upsample")?,
            solid: ps(device, "ps_solid")?,
            pix_avg: ps(device, "ps_pix_avg")?,
            pix_mean: ps(device, "ps_pix_mean")?,
            pix_out: ps(device, "ps_pix_out")?,
            tile_diff: cs.ok_or_else(|| CaptureError::Device("compute shader".into()))?,
        })
    }
}
