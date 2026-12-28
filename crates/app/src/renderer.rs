use std::sync::Arc;

use anyhow::{Context, Result};
use bytemuck::{Pod, Zeroable};
use textgroove_core::{CellMode, GpuCell, GridSize, build_atlas, text_glyph};
use wgpu::util::DeviceExt;
use winit::window::Window;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    grid_w: u32,
    grid_h: u32,
    glyph_count: u32,
    cell_mode: u32,
    rect_x: f32,
    rect_y: f32,
    rect_w: f32,
    rect_h: f32,
    bg_color: [f32; 4],
    hud_len: u32,
    hud_scale: u32,
    _pad: [u32; 2],
}

/// Longest status message that can be shown.
const HUD_CAPACITY: usize = 64;

pub struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    uniform_buffer: wgpu::Buffer,
    cell_buffer: wgpu::Buffer,
    hud_buffer: wgpu::Buffer,
    atlas_view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    grid_size: GridSize,
    glyph_count: u32,
}

impl Renderer {
    pub fn new(window: Arc<Window>, grid_size: GridSize) -> Result<Self> {
        let size = window.inner_size();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let surface = instance
            .create_surface(window)
            .context("failed to create wgpu surface")?;

        let adapter = pollster_block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .context("failed to find suitable GPU adapter")?;

        let (device, queue) = pollster_block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("textgroove device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            default_queue: wgpu::QueueDescriptor::default(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        }))
        .context("failed to create wgpu device")?;

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !format!("{f:?}").contains("Srgb"))
            .unwrap_or(caps.formats[0]);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        // Upload 8x8 monochrome bitmap font atlas (R8Unorm).
        let atlas = build_atlas();
        let atlas_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glyph atlas"),
            size: wgpu::Extent3d {
                width: atlas.width,
                height: atlas.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &atlas_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &atlas.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(atlas.width),
                rows_per_image: Some(atlas.height),
            },
            wgpu::Extent3d {
                width: atlas.width,
                height: atlas.height,
                depth_or_array_layers: 1,
            },
        );
        let atlas_view = atlas_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let initial_uniforms = Uniforms {
            grid_w: grid_size.width,
            grid_h: grid_size.height,
            glyph_count: atlas.glyph_count,
            cell_mode: 0,
            rect_x: 0.0,
            rect_y: 0.0,
            rect_w: 1.0,
            rect_h: 1.0,
            bg_color: [0.0, 0.0, 0.0, 1.0],
            hud_len: 0,
            hud_scale: 1,
            _pad: [0; 2],
        };
        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("uniforms"),
            contents: bytemuck::bytes_of(&initial_uniforms),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let initial_cells = vec![GpuCell::zeroed(); grid_size.cell_count()];
        let cell_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("cells"),
            contents: bytemuck::cast_slice(&initial_cells),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });

        let hud_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("hud text"),
            contents: bytemuck::cast_slice(&[0u32; HUD_CAPACITY]),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("textgroove bind group layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let bind_group = Self::create_bind_group(
            &device,
            &bind_group_layout,
            &uniform_buffer,
            &cell_buffer,
            &atlas_view,
            &hud_buffer,
        );

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("textgroove shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("textgroove pipeline layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("textgroove pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        Ok(Self {
            surface,
            device,
            queue,
            config,
            pipeline,
            bind_group_layout,
            uniform_buffer,
            cell_buffer,
            hud_buffer,
            atlas_view,
            bind_group,
            grid_size,
            glyph_count: atlas.glyph_count,
        })
    }

    fn create_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniform_buffer: &wgpu::Buffer,
        cell_buffer: &wgpu::Buffer,
        atlas_view: &wgpu::TextureView,
        hud_buffer: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("textgroove bind group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: cell_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: hud_buffer.as_entire_binding(),
                },
            ],
        })
    }

    pub fn resize_surface(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }

    pub fn set_grid_size(&mut self, grid_size: GridSize) {
        if self.grid_size == grid_size {
            return;
        }
        self.grid_size = grid_size;
        let initial_cells = vec![GpuCell::zeroed(); grid_size.cell_count()];
        self.cell_buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("cells"),
                contents: bytemuck::cast_slice(&initial_cells),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            });
        self.bind_group = Self::create_bind_group(
            &self.device,
            &self.bind_group_layout,
            &self.uniform_buffer,
            &self.cell_buffer,
            &self.atlas_view,
            &self.hud_buffer,
        );
    }

    /// Computes letterboxed (or integer-scaled when cleanly fitting) display rectangle in `[0..1]`.
    fn compute_rect(&self, cell_mode: CellMode) -> (f32, f32, f32, f32) {
        let win_w = self.config.width.max(1) as f32;
        let win_h = self.config.height.max(1) as f32;
        let grid_w = self.grid_size.width as f32;
        let grid_h = self.grid_size.height as f32;

        // Prefer integer scaling per cell when it gives a snug fit (>= 1 px per cell),
        // falling back to aspect-preserving letterbox otherwise.
        let scale_w = win_w / grid_w;
        let scale_h = win_h / grid_h;
        let fit_scale = scale_w.min(scale_h);

        let (draw_w, draw_h) = match cell_mode {
            CellMode::Pixel => {
                let int_s = fit_scale.floor();
                if int_s >= 1.0 && (grid_w * int_s) >= win_w * 0.85 {
                    (grid_w * int_s, grid_h * int_s)
                } else {
                    (grid_w * fit_scale, grid_h * fit_scale)
                }
            }
            CellMode::Glyph => (grid_w * fit_scale, grid_h * fit_scale),
        };

        let rect_w = draw_w / win_w;
        let rect_h = draw_h / win_h;
        let rect_x = (1.0 - rect_w) * 0.5;
        let rect_y = (1.0 - rect_h) * 0.5;
        (rect_x, rect_y, rect_w, rect_h)
    }

    pub fn render(
        &mut self,
        cells: &[GpuCell],
        cell_mode: CellMode,
        bg_color: [f32; 4],
        hud: &str,
    ) -> bool {
        let mut glyphs = [0u32; HUD_CAPACITY];
        let mut hud_len = 0;
        for (slot, ch) in glyphs.iter_mut().zip(hud.chars()) {
            *slot = text_glyph(ch);
            hud_len += 1;
        }
        self.queue
            .write_buffer(&self.hud_buffer, 0, bytemuck::cast_slice(&glyphs));
        // Grow with the window, but shrink if the message would not fit.
        let fits = self.config.width / ((hud_len + 2) * 8);
        let hud_scale = (self.config.height / 270).max(2).min(fits).max(1);

        let (rect_x, rect_y, rect_w, rect_h) = self.compute_rect(cell_mode);
        let uniforms = Uniforms {
            grid_w: self.grid_size.width,
            grid_h: self.grid_size.height,
            glyph_count: self.glyph_count,
            cell_mode: match cell_mode {
                CellMode::Glyph => 0,
                CellMode::Pixel => 1,
            },
            rect_x,
            rect_y,
            rect_w,
            rect_h,
            bg_color,
            hud_len,
            hud_scale,
            _pad: [0; 2],
        };
        self.queue
            .write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));
        self.queue
            .write_buffer(&self.cell_buffer, 0, bytemuck::cast_slice(cells));

        let output = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(tex)
            | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
            wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated => {
                return false;
            }
            wgpu::CurrentSurfaceTexture::Timeout
            | wgpu::CurrentSurfaceTexture::Occluded
            | wgpu::CurrentSurfaceTexture::Validation => {
                return true;
            }
        };
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("textgroove encoder"),
            });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("textgroove pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }

        self.queue.submit(Some(encoder.finish()));
        self.queue.present(output);
        true
    }
}

/// Minimal synchronous future executor so we avoid adding pollster/tokio just for startup.
fn pollster_block_on<F: std::future::Future>(future: F) -> F::Output {
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
    fn noop(_: *const ()) {}
    fn clone(p: *const ()) -> RawWaker {
        RawWaker::new(p, &VTABLE)
    }
    const VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
    let waker = unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) };
    let mut cx = Context::from_waker(&waker);
    let mut fut = std::pin::pin!(future);
    loop {
        if let Poll::Ready(val) = fut.as_mut().poll(&mut cx) {
            return val;
        }
        std::thread::yield_now();
    }
}
