//! Two presented planes as one image: the console's display puts the second
//! (the interface) over the first (the scene), each scaled to the screen.
//! The game presents so on Series S.

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{PCSTR, s};

use crate::host::Host;

const SOURCE: &str = crate::shader_sources::COMPOSE;

pub(crate) fn fit_span(source: (u32, u32), output: (u32, u32)) -> [f32; 2] {
    let (source_width, source_height) = (source.0 as f32, source.1 as f32);
    let (output_width, output_height) = (output.0 as f32, output.1 as f32);
    let source_aspect = source_width / source_height;
    let output_aspect = output_width / output_height;
    if source_aspect > output_aspect {
        [1.0, output_aspect / source_aspect]
    } else {
        [source_aspect / output_aspect, 1.0]
    }
}

/// Where a picture fitted by `span` lies in an output of `size`: top,
/// left, width, height in pixels, as the pixel shader places it.
pub(crate) fn fit_rect(span: [f32; 2], (width, height): (u32, u32)) -> [u32; 4] {
    let w = ((span[0] * width as f32).round() as u32).min(width);
    let h = ((span[1] * height as f32).round() as u32).min(height);
    [(height - h) / 2, (width - w) / 2, w, h]
}

pub(crate) struct Composer {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    views: Vec<ID3D12DescriptorHeap>,
    step: u32,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Composer {}
// SAFETY: as above.
unsafe impl Sync for Composer {}

fn compile(entry: PCSTR, target: PCSTR) -> windows::core::Result<Vec<u8>> {
    crate::host::compile(SOURCE, entry, target)
}

impl Composer {
    pub(crate) fn new(host: &Host, format: DXGI_FORMAT) -> windows::core::Result<Self> {
        let (vs, ps) = (
            compile(s!("vs"), s!("vs_5_1"))?,
            compile(s!("ps"), s!("ps_5_1"))?,
        );
        // SAFETY: the programs' own bytes, alive through the calls.
        unsafe {
            let device = &host.device;
            let root: ID3D12RootSignature = device.CreateRootSignature(0, &vs)?;
            let code = |b: &[u8]| D3D12_SHADER_BYTECODE {
                pShaderBytecode: b.as_ptr().cast(),
                BytecodeLength: b.len(),
            };
            let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                VS: code(&vs),
                PS: code(&ps),
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                ..Default::default()
            };
            desc.RTVFormats[0] = format;
            desc.BlendState.RenderTarget[0].RenderTargetWriteMask =
                D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8;
            let pso = device.CreateGraphicsPipelineState(&desc)?;
            Ok(Composer {
                root,
                pso,
                views: Vec::new(),
                step: device
                    .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV),
            })
        }
    }

    /// Each presenter command-list slot owns its own pair of SRVs. The swap
    /// chain may have several outstanding presents; the slot is selected by
    /// the completion fence, and its descriptors are only overwritten on reuse.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record(
        &mut self,
        host: &Host,
        slot: usize,
        list: &ID3D12GraphicsCommandList,
        planes: [(&ID3D12Resource, DXGI_FORMAT); 2],
        back: &ID3D12Resource,
        (width, height): (u32, u32),
        span: [f32; 2],
    ) -> windows::core::Result<()> {
        while self.views.len() <= slot {
            let heap = unsafe {
                host.device
                    .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                        NumDescriptors: 2,
                        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                        NodeMask: 0,
                    })?
            };
            self.views.push(heap);
        }
        let views = &self.views[slot];
        // SAFETY: an open list; the views are made in slots no frame in flight
        // reads; live textures.
        unsafe {
            let (cpu, gpu) = (
                views.GetCPUDescriptorHandleForHeapStart(),
                views.GetGPUDescriptorHandleForHeapStart(),
            );
            for (i, plane) in planes.iter().enumerate() {
                let at = D3D12_CPU_DESCRIPTOR_HANDLE {
                    ptr: cpu.ptr + (i * self.step as usize),
                };
                let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: plane.1,
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV {
                            MipLevels: 1,
                            ..Default::default()
                        },
                    },
                };
                host.device
                    .CreateShaderResourceView(Some(plane.0), Some(&desc), at);
            }
            let rtv = host.rtv(Some(back), None);
            list.OMSetRenderTargets(1, Some(&rtv), false, None);
            list.SetDescriptorHeaps(&[Some(views.clone())]);
            list.SetGraphicsRootSignature(&self.root);
            list.SetPipelineState(&self.pso);
            list.SetGraphicsRootDescriptorTable(0, gpu);
            // One plane given as both (the picture fitted into bars, with no
            // interface plane): none is blended over it.
            use windows::core::Interface;
            let single = planes[0].0.as_raw() == planes[1].0.as_raw();
            let fit = [
                span[0].to_bits(),
                span[1].to_bits(),
                u32::from(span != [1.0, 1.0]),
                u32::from(single),
            ];
            list.SetGraphicsRoot32BitConstants(1, fit.len() as u32, fit.as_ptr().cast(), 0);
            list.IASetPrimitiveTopology(
                windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
            );
            list.RSSetViewports(&[D3D12_VIEWPORT {
                Width: width as f32,
                Height: height as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]);
            list.RSSetScissorRects(&[windows::Win32::Foundation::RECT {
                left: 0,
                top: 0,
                right: width as i32,
                bottom: height as i32,
            }]);
            list.DrawInstanced(3, 1, 0, 0);
        }
        Ok(())
    }
}

/// Select a legal float-sampled view of a display plane, preserving a typed
/// resource's format. Typeless resources use the corresponding display type.
pub(crate) fn view(d: &D3D12_RESOURCE_DESC) -> Option<DXGI_FORMAT> {
    if d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || d.DepthOrArraySize != 1
        || d.SampleDesc.Count != 1
        || d.Flags.contains(D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE)
    {
        return None;
    }
    match d.Format.0 {
        9 => Some(DXGI_FORMAT_R16G16B16A16_FLOAT),
        23 => Some(DXGI_FORMAT_R10G10B10A2_UNORM),
        27 => Some(DXGI_FORMAT_R8G8B8A8_UNORM),
        90 => Some(DXGI_FORMAT_B8G8R8A8_UNORM),
        10 | 11 | 13 | 24 | 26 | 28 | 29 | 31 | 67 | 87 | 91 => Some(d.Format),
        _ => None,
    }
}

#[cfg(all(test, feature = "diagnostics"))]
mod tests {
    use super::*;

    /// A one-row render target `width` pixels wide, left in the render-target state.
    fn create_render_target(host: &Host, width: u64, format: DXGI_FORMAT) -> ID3D12Resource {
        let mut resource = None;
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: width,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        // SAFETY: a valid description and heap; the out pointer is ours.
        unsafe {
            host.device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_DEFAULT,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                    None,
                    &mut resource,
                )
                .unwrap()
        };
        resource.unwrap()
    }

    /// Closes and runs `list` after copying the first three RGBA8 pixels of
    /// `output` (in the render-target state) out, and returns them.
    fn readback_rgba(host: &Host, list: crate::host::HostList, output: &ID3D12Resource) -> [u8; 12] {
        // SAFETY: an open list; `output` is in the render-target state and
        // moves to copy-source before the copy; the buffer is read after the
        // list has run.
        unsafe {
            list.list.ResourceBarrier(&[crate::host::transition(
                output,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            let (buffer, footprint) =
                crate::capture::read_back(&host.device, &list.list, output).unwrap();
            list.close();
            host.execute(&[&list]);
            host.device.GetDeviceRemovedReason().unwrap();
            let mut mapped = std::ptr::null_mut();
            buffer.Map(0, None, Some(&mut mapped)).unwrap();
            let start = mapped.cast::<u8>().add(footprint.Offset as usize);
            let pixels: [u8; 12] = std::slice::from_raw_parts(start, 12).try_into().unwrap();
            buffer.Unmap(0, None);
            pixels
        }
    }

    #[test]
    fn composes_scaled_premultiplied_plane_on_gpu() {
        let Some(host) = crate::host::host() else {
            eprintln!("skipping display-plane readback: no D3D12 device");
            return;
        };
        let format = DXGI_FORMAT_R8G8B8A8_UNORM;
        let mut compositor = Composer::new(host, format).unwrap();
        let list = host.new_list().unwrap();
        // A half-red base at one resolution. The overlay at output resolution
        // contains transparent, half-opaque green and fully opaque blue pixels.
        let base = create_render_target(host, 1, format);
        let overlay = create_render_target(host, 3, format);
        let output = create_render_target(host, 3, format);
        let target = D3D12_RESOURCE_STATE_RENDER_TARGET;
        let read = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
        let cmds = &list.list;
        unsafe {
            cmds.ClearRenderTargetView(host.rtv(Some(&base), None), &[0.5, 0.0, 0.0, 1.0], None);
            let overlay_rtv = host.rtv(Some(&overlay), None);
            let colors = [
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 0.5, 0.0, 0.5],
                [0.0, 0.0, 1.0, 1.0],
            ];
            for (i, color) in colors.iter().enumerate() {
                let rect = windows::Win32::Foundation::RECT {
                    left: i as i32,
                    right: i as i32 + 1,
                    top: 0,
                    bottom: 1,
                };
                cmds.ClearRenderTargetView(overlay_rtv, color, Some(&[rect]));
            }
            cmds.ResourceBarrier(&[
                crate::host::transition(&base, target, read),
                crate::host::transition(&overlay, target, read),
            ]);
            compositor
                .record(
                    host,
                    0,
                    cmds,
                    [(&base, format), (&overlay, format)],
                    &output,
                    (3, 1),
                    [1.0, 1.0],
                )
                .unwrap();
        }
        let pixels = readback_rgba(host, list, &output);
        for (actual, expected) in pixels
            .iter()
            .zip([128, 0, 0, 255, 64, 128, 0, 255, 0, 0, 255, 255])
        {
            assert!(
                actual.abs_diff(expected) <= 1,
                "unexpected composite {pixels:?}"
            );
        }
        eprintln!("D3D12 display-plane readback RGBA: {pixels:?}");
    }

    /// NaN and +Inf in either plane never come out white, nor take the other
    /// plane's colour with them.
    #[test]
    fn nan_and_inf_inputs_avoid_white_frame_on_gpu() {
        let Some(host) = crate::host::host() else {
            eprintln!("skipping NaN display-plane readback: no D3D12 device");
            return;
        };
        let out_format = DXGI_FORMAT_R8G8B8A8_UNORM;
        let hdr_format = DXGI_FORMAT_R16G16B16A16_FLOAT;
        let mut compositor = Composer::new(host, out_format).unwrap();
        let list = host.new_list().unwrap();
        let scene = create_render_target(host, 3, hdr_format);
        let overlay = create_render_target(host, 3, hdr_format);
        let output = create_render_target(host, 3, out_format);
        let target = D3D12_RESOURCE_STATE_RENDER_TARGET;
        let read = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
        let cmds = &list.list;
        // SAFETY: an open list; live textures, each in the state the barriers say.
        unsafe {
            let scene_rtv = host.rtv(Some(&scene), None);
            let overlay_rtv = host.rtv(Some(&overlay), None);
            // Pixel 0: NaN scene, transparent overlay: black, not white.
            // Pixel 1: +Inf scene, opaque blue overlay: +Inf * (1 - 1) is no NaN; blue.
            // Pixel 2: red scene, NaN overlay: the scene's red stays.
            let scene_px = [
                [f32::NAN, f32::NAN, f32::NAN, 1.0],
                [f32::INFINITY, f32::INFINITY, f32::INFINITY, 1.0],
                [1.0, 0.0, 0.0, 1.0],
            ];
            let overlay_px = [
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 1.0],
                [f32::NAN, f32::NAN, f32::NAN, f32::NAN],
            ];
            for (i, (sc, ov)) in scene_px.iter().zip(&overlay_px).enumerate() {
                let rect = windows::Win32::Foundation::RECT {
                    left: i as i32,
                    right: i as i32 + 1,
                    top: 0,
                    bottom: 1,
                };
                cmds.ClearRenderTargetView(scene_rtv, sc, Some(&[rect]));
                cmds.ClearRenderTargetView(overlay_rtv, ov, Some(&[rect]));
            }
            cmds.ResourceBarrier(&[
                crate::host::transition(&scene, target, read),
                crate::host::transition(&overlay, target, read),
            ]);
            compositor
                .record(
                    host,
                    0,
                    cmds,
                    [(&scene, hdr_format), (&overlay, hdr_format)],
                    &output,
                    (3, 1),
                    [1.0, 1.0],
                )
                .unwrap();
        }
        let pixels = readback_rgba(host, list, &output);
        eprintln!("D3D12 NaN/Inf display-plane readback RGBA: {pixels:?}");
        assert_eq!(pixels, [0, 0, 0, 255, 0, 0, 255, 255, 255, 0, 0, 255]);
    }
}

#[cfg(test)]
mod fit_tests {
    use super::{compile, fit_span};
    use windows::core::s;

    #[test]
    fn fits_content_inside_the_output_without_distortion() {
        let close = |actual: [f32; 2], expected: [f32; 2]| {
            assert!((actual[0] - expected[0]).abs() < 1e-6);
            assert!((actual[1] - expected[1]).abs() < 1e-6);
        };
        close(fit_span((3840, 2160), (3440, 1440)), [2560.0 / 3440.0, 1.0]);
        close(fit_span((3840, 2160), (2560, 1600)), [1.0, 0.9]);
        close(fit_span((3440, 1440), (3840, 2160)), [1.0, 32.0 / 43.0]);
        assert_eq!(fit_span((3840, 2160), (2560, 1440)), [1.0, 1.0]);
    }

    #[test]
    fn the_pictures_rectangle_in_the_output() {
        use super::fit_rect;
        // 16:9 at 1440 rows on a 3440x1440 monitor: bars of 440 at the sides.
        assert_eq!(fit_rect(fit_span((2560, 1440), (3440, 1440)), (3440, 1440)), [0, 440, 2560, 1440]);
        // On 2560x1600: bars of 80 at the top and bottom.
        assert_eq!(fit_rect(fit_span((2560, 1440), (2560, 1600)), (2560, 1600)), [80, 0, 2560, 1440]);
        // No bars: the whole output.
        assert_eq!(fit_rect([1.0, 1.0], (2560, 1440)), [0, 0, 2560, 1440]);
    }

    #[test]
    fn presentation_shaders_compile() {
        compile(s!("vs"), s!("vs_5_1")).unwrap();
        compile(s!("ps"), s!("ps_5_1")).unwrap();
    }

    /// NaN comes out black (not white) and each plane is made clean before
    /// the blend, so `+Inf * 0` is no NaN behind an opaque overlay.
    #[test]
    fn planes_are_made_clean_before_the_blend() {
        let source = super::SOURCE;
        assert!(source.contains("> 0x7F800000u ? 0.0 : saturate(x)"), "clean1 must take NaN to 0.0");
        assert!(
            source.contains("clean(clean(o.rgb) + clean(s.rgb) * (1 - clean1(o.a)))"),
            "the planes must be made clean before the blend"
        );
        // The letterbox and the single plane stay.
        assert!(source.contains("cbuffer Fit : register(b0) { float2 span; uint fitted; uint single; };"));
        assert!(source.contains("single != 0 ? float4(0, 0, 0, 0)"));
    }
}
