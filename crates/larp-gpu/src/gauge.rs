//! The driving gauge: a see-through rev counter drawn at the bottom right of the presented frame while the
//! player drives (racing-game style: ticks, red zone, needle, the gear in a circle at the centre that turns
//! yellow while the clutch is held, the speed in large italic digits). Fed by the manual gearbox
//! (`larp_hle::manual_gearbox`) with each update of the player's gearbox ([`set`]); hidden a moment after
//! the last. Drawn by `gauge/gauge.hlsl` with premultiplied alpha into the back buffer, after the title's
//! picture and before the layer's panels. `LARP_GAUGE=0`: never drawn; `LARP_GAUGE_UNITS=kmh` for km/h;
//! `LARP_GAUGE_SCALE` (0.5 to 2) its size.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

const VS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/gauge_vs.dxil"));
const PS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/gauge_ps.dxil"));
/// The glyph atlas (1024 x 160, one byte a texel): 0-9, N, R and MPH / KM/H large, 0-9 small.
const ATLAS: &[u8] = include_bytes!("gauge/atlas.r8");
const CONSTANTS: u32 = 16;
/// Hidden this long after the last reading (another drives); leaving the car hides it at once ([`set_out`]).
/// At 400 ms it blinked off now and then while driving, when the readings paused (2026-12-07).
const SHOWN_FOR: Duration = Duration::from_millis(1500);
/// The player is out of any vehicle (the layer's word, each input poll): hidden at once.
static OUT: AtomicBool = AtomicBool::new(false);

/// Whether the player is out of any vehicle (hides the gauge at once).
pub fn set_out(out: bool) {
    OUT.store(out, Ordering::Relaxed);
}

/// One reading of the player's car.
#[derive(Clone, Copy, Debug)]
pub struct Reading {
    pub rpm: f32,
    /// The engine's top (its rev limiter), rpm.
    pub top_rpm: f32,
    /// -1 reverse, 0 neutral, 1.. the forward gears.
    pub gear: i32,
    pub clutch: bool,
    /// Metres a second, if known.
    pub speed: Option<f32>,
}

struct Shown {
    reading: Reading,
    at: Instant,
    /// The needle and the speed as drawn (eased toward the readings).
    rpm: f32,
    speed: f32,
    drawn: Option<Instant>,
}

static LAST: Mutex<Option<Shown>> = Mutex::new(None);

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_GAUGE").map_or(true, |v| v.trim() != "0"))
}

fn kmh() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_GAUGE_UNITS").is_ok_and(|v| v.trim().eq_ignore_ascii_case("kmh")))
}

fn scale() -> f32 {
    static S: OnceLock<f32> = OnceLock::new();
    *S.get_or_init(|| std::env::var("LARP_GAUGE_SCALE").ok().and_then(|v| v.trim().parse().ok()).filter(|s: &f32| (0.5..=2.0).contains(s)).unwrap_or(1.0))
}

/// The player's car now.
pub fn set(reading: Reading) {
    if !enabled() || !reading.rpm.is_finite() || !(reading.top_rpm > 500.0) {
        return;
    }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    match last.as_mut() {
        Some(s) => {
            s.reading = reading;
            s.at = now;
        }
        None => {
            *last = Some(Shown { reading, at: now, rpm: reading.rpm, speed: reading.speed.unwrap_or(0.0), drawn: None })
        }
    }
}

/// Whether the gauge shows (a reading came lately).
pub(crate) fn shown() -> bool {
    enabled() && !OUT.load(Ordering::Relaxed) && LAST.lock().is_ok_and(|l| l.as_ref().is_some_and(|s| s.at.elapsed() < SHOWN_FOR))
}

struct Pass {
    views: ID3D12DescriptorHeap,
    gpu: u64,
    root: ID3D12RootSignature,
    _atlas: ID3D12Resource,
    made: Mutex<Vec<(i32, Option<ID3D12PipelineState>)>>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| {
        if VS.is_empty() || PS.is_empty() {
            tracing::warn!("gauge: its shaders were not compiled (no dxc at build); not drawn");
            return None;
        }
        match Pass::new(device) {
            Ok(p) => Some(p),
            Err(e) => {
                tracing::error!(error = %e, "gauge: could not be made; not drawn");
                None
            }
        }
    })
    .as_ref()
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        let range = D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 1,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: 0,
        };
        let params = [
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: &range },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 0, Num32BitValues: CONSTANTS },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
        ];
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: 0,
            pStaticSamplers: std::ptr::null(),
            Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
        };
        // SAFETY: descriptions of live data through each call; the atlas copied into the buffer's mapping.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
            // The atlas: a buffer in upload memory the shader reads as raw words.
            let size = ATLAS.len().next_multiple_of(4) as u64;
            let mut atlas: Option<ID3D12Resource> = None;
            device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: size,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_GENERIC_READ,
                None,
                &mut atlas,
            )?;
            let atlas = atlas.ok_or_else(windows::core::Error::empty)?;
            let mut at = std::ptr::null_mut();
            atlas.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }), Some(&mut at))?;
            std::ptr::copy_nonoverlapping(ATLAS.as_ptr(), at.cast::<u8>(), ATLAS.len());
            atlas.Unmap(0, None);
            let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 1,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        FirstElement: 0,
                        NumElements: (size / 4) as u32,
                        StructureByteStride: 0,
                        Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                    },
                },
            };
            device.CreateShaderResourceView(&atlas, Some(&view), views.GetCPUDescriptorHandleForHeapStart());
            Ok(Pass { gpu: views.GetGPUDescriptorHandleForHeapStart().ptr, views, root, _atlas: atlas, made: Mutex::default() })
        }
    }

    fn pipeline(&self, device: &ID3D12Device, format: DXGI_FORMAT) -> Option<ID3D12PipelineState> {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, p)) = made.iter().find(|m| m.0 == format.0) {
            return p.clone();
        }
        let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() };
        let mut blending = D3D12_BLEND_DESC::default();
        let t = &mut blending.RenderTarget[0];
        t.BlendEnable = true.into();
        t.SrcBlend = D3D12_BLEND_ONE;
        t.DestBlend = D3D12_BLEND_INV_SRC_ALPHA;
        t.BlendOp = D3D12_BLEND_OP_ADD;
        t.SrcBlendAlpha = D3D12_BLEND_ONE;
        t.DestBlendAlpha = D3D12_BLEND_INV_SRC_ALPHA;
        t.BlendOpAlpha = D3D12_BLEND_OP_ADD;
        t.RenderTargetWriteMask = D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8;
        let mut targets = [DXGI_FORMAT_UNKNOWN; 8];
        targets[0] = format;
        // SAFETY: the description points at live data through the call.
        let made_now = unsafe {
            device.CreateGraphicsPipelineState::<ID3D12PipelineState>(&D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&self.root),
                VS: code(VS),
                PS: code(PS),
                BlendState: blending,
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: targets,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            })
        };
        let pipeline = match made_now {
            Ok(p) => Some(p),
            Err(e) => {
                tracing::error!(error = %e, format = format.0, "gauge: no pipeline for this back buffer; not drawn");
                None
            }
        };
        made.push((format.0, pipeline.clone()));
        pipeline
    }
}

#[repr(C)]
struct Constants {
    origin: [f32; 2],
    size: f32,
    rpm: f32,
    red: f32,
    maxk: f32,
    gear: f32,
    clutch: f32,
    speed: f32,
    units: f32,
    hdr: f32,
    white: f32,
    alpha: f32,
    pad: [f32; 3],
}

/// Records the gauge's draw into `list` over `back` (a render target of `size` and `format`, in the render
/// target state). Sets the list's descriptor heap, root signature, pipeline, target, viewport, scissor and
/// topology and puts none of them back.
pub(crate) fn record(host: &crate::host::Host, list: &ID3D12GraphicsCommandList, back: &ID3D12Resource, size: [u32; 2], format: DXGI_FORMAT) {
    let Some((reading, rpm, speed)) = ({
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        last.as_mut().filter(|s| s.at.elapsed() < SHOWN_FOR).map(|s| {
            // Eased toward the reading: a needle that sweeps, not one that jumps.
            let now = Instant::now();
            let dt = s.drawn.map_or(0.0, |d| now.duration_since(d).as_secs_f32()).min(0.1);
            s.drawn = Some(now);
            let k = 1.0 - (-dt * 18.0).exp();
            s.rpm += (s.reading.rpm - s.rpm) * k;
            if let Some(v) = s.reading.speed {
                s.speed += (v - s.speed) * (1.0 - (-dt * 10.0).exp());
            }
            (s.reading, s.rpm, s.speed)
        })
    }) else {
        return;
    };
    let Some(pass) = pass(&host.device) else { return };
    let Some(pipeline) = pass.pipeline(&host.device, format) else { return };
    // The dial's top: the limiter and half a thousand more, up to the next thousand (6,000 -> 7, 7,200 -> 8).
    let maxk = ((reading.top_rpm + 500.0) / 1000.0).ceil().clamp(3.0, 12.0);
    let red = (reading.top_rpm * 0.88 / 1000.0 / maxk).clamp(0.3, 1.0);
    let dial = (size[1] as f32 * 0.22 * scale()).round();
    let (w, h) = ((dial * 1.22).ceil(), (dial * 1.08).ceil());
    let margin = (size[1] as f32 * 0.035).round();
    let left = (size[0] as f32 - margin - w).max(0.0);
    let top = (size[1] as f32 - margin - h).max(0.0);
    let gear = match reading.gear {
        -1 => 11.0,
        0 => 10.0,
        g @ 1..=9 => g as f32,
        _ => -1.0,
    };
    let units = kmh();
    let shown_speed = if units { speed * 3.6 } else { speed * 2.236_936 };
    let white = crate::hdr::hdr10_ui_white();
    let constants = Constants {
        origin: [left, top],
        size: dial,
        rpm: rpm / (maxk * 1000.0),
        red,
        maxk,
        gear,
        clutch: if reading.clutch { 1.0 } else { 0.0 },
        speed: if reading.speed.is_some() { shown_speed.round().max(0.0) } else { 0.0 },
        units: if units { 1.0 } else { 0.0 },
        hdr: if white.is_some() { 1.0 } else { 0.0 },
        white: white.unwrap_or(0.0),
        alpha: 1.0,
        pad: [0.0; 3],
    };
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Ordering::Relaxed) {
        tracing::info!(dial, format = format.0, hdr = white.is_some(), "gauge: drawn");
    }
    // SAFETY: an open list; the pass's own objects live as long as the process; the back buffer is a
    // render target in that state (the caller's).
    unsafe {
        let target = host.rtv(0, Some(back), None);
        list.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        list.SetGraphicsRootSignature(&pass.root);
        list.SetPipelineState(&pipeline);
        list.SetGraphicsRootDescriptorTable(0, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu });
        list.SetGraphicsRoot32BitConstants(1, CONSTANTS, (&raw const constants).cast(), 0);
        list.OMSetRenderTargets(1, Some(&target), false, None);
        list.RSSetViewports(&[D3D12_VIEWPORT { TopLeftX: left, TopLeftY: top, Width: w, Height: h, MinDepth: 0.0, MaxDepth: 1.0 }]);
        list.RSSetScissorRects(&[RECT { left: left as i32, top: top as i32, right: (left + w) as i32, bottom: (top + h) as i32 }]);
        list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(4));
        list.DrawInstanced(3, 1, 0, 0);
    }
}
