//! Clearing the corners a Wayland client-side frame leaves outside its rounded window.
//!
//! Under `sctk-adwaita` the frame draws the window's shadow and its one-point visible border on
//! subsurfaces around the content, and rounds the window's corners while it floats
//! (`vendor/sctk-adwaita`). The content's own surface is a rectangle, so its square corners would
//! show past that border. This fades the pixels outside the arc at the two bottom corners, which
//! the frame's border covers, so the surface composites them fully transparent. The top corners
//! need nothing under a frame with a headerbar, whose own surface covers the content's top edge;
//! a frame without one (around a window that draws its own title bar, `titlebar::linux`) leaves
//! the content its top corners too, and all four fade ([`Rounding::top`]).
//!
//! The fade multiplies whatever the app drew there, so it assumes the content is opaque in the
//! corner squares: Rune's root fill is (an app's window is opaque unless it asked to be
//! translucent, and then its own alpha fades with the corners rather than behind them). A pixel the
//! arc crosses keeps its colour and loses the same share of its alpha, which is the frame's ring's
//! own antialiasing, so the two meet without a seam. On the sRGB view `srgb_blend(false)` draws
//! into, the one-pixel fade's encoded colour can sit a step above what its alpha alone would say:
//! the blend is linear while the stored value is encoded, the same rounding Rune's own blending
//! takes there.

/// The corners a client-side frame leaves the window's content round.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rounding {
    /// The arcs' radius in device pixels; zero for a square window.
    pub radius: f32,
    /// The top two corners are round as well as the bottom two: the frame has no headerbar.
    pub top: bool,
}

impl Rounding {
    /// A window with square corners: maximized, tiled, full screen, or without such a frame.
    pub const SQUARE: Rounding = Rounding { radius: 0., top: false };

    /// The bottom two corners at `radius` device pixels, under a frame with a headerbar.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn bottom(radius: f32) -> Self { Self { radius, top: false } }

    /// Whether any corner is round.
    pub fn is_round(self) -> bool { self.radius > 0. }

    /// Each round corner's arc centre in a `size` target, with the way its square reaches from
    /// there to the window's edges (`-1` left or up, `1` right or down): bottom left, bottom
    /// right, then the top two.
    pub fn corners(self, size: (f32, f32)) -> impl Iterator<Item = ((f32, f32), (f32, f32))> {
        let (r, (width, height)) = (self.radius, size);
        [
            ((r, height - r), (-1., 1.)),
            ((width - r, height - r), (1., 1.)),
            ((r, r), (-1., -1.)),
            ((width - r, r), (1., -1.)),
        ]
        .into_iter()
        .take(if !self.is_round() { 0 } else if self.top { 4 } else { 2 })
    }
}

/// A pipeline that fades out what is outside a rounded corner's arc, and leaves everything inside
/// it. It multiplies the target by the arc's coverage, so a pixel the arc crosses keeps exactly its
/// share of the frame's antialiased ring: no jagged seam between them. Only each corner's square is
/// drawn at all, and every other pixel of the target keeps what it had.
///
/// The multiply is a blend, and a blend into an sRGB view happens in linear light — the hardware
/// decodes the stored pixels, blends, and encodes the result — which is the space Rune's own
/// blending there works in. The linear view `srgb_blend(true)` draws into needs no conversion at
/// all, so the fade is the same on both; a fully faded pixel is clear either way.
pub struct CsdCorners {
    pipeline: wgpu::RenderPipeline,
    format: wgpu::TextureFormat,
    vertices: rune_staging::OwnedBuffer,
    /// The corners and target size the vertices were written for.
    prepared: Option<(Rounding, (u32, u32))>,
}

impl CsdCorners {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        // A vertex is its clip-space position, its corner arc's centre in device pixels, and the
        // arc's radius.
        let vertex = std::mem::size_of::<f32>() as wgpu::BufferAddress;
        let stride = 5 * vertex;
        let cache = super::pipelines::cache::for_device(device);
        let pipeline = cache
            .as_ref()
            .and_then(|c| c.get_csd_corners(format))
            .unwrap_or_else(|| {
                let shader = cache
                    .as_ref()
                    .and_then(|c| c.get_csd_corners_shader())
                    .unwrap_or_else(|| {
                        let shader = crate::dxbc::TrackedShader::from_wgsl(
                            device,
                            Some("rounded corners"),
                            r#"
// `centre` is the corner arc's centre in device pixels, flat across the corner's square, and
// `radius` is the arc's radius in device pixels, so the fade is one pixel wide whatever the scale.
// Measuring from `@builtin(position).xy` uses the rasterizer's exact pixel centre instead of an
// interpolated quad coordinate that can drift by subpixel ULPs on D3D12.
struct Vertex {
    @builtin(position) at: vec4<f32>,
    @location(0) @interpolate(flat) centre: vec2<f32>,
    @location(1) @interpolate(flat) radius: f32,
};

@vertex fn vs(@location(0) at: vec2<f32>, @location(1) centre: vec2<f32>, @location(2) radius: f32) -> Vertex {
    return Vertex(vec4(at, 0.0, 1.0), centre, radius);
}

@fragment fn fs(frag: Vertex) -> @location(0) vec4<f32> {
    // How much of this pixel the arc leaves: one inside the content's corner, none outside it, and
    // a pixel's width of fade across the arc itself. `a` is what is cleared, so the target is
    // multiplied by `1 - a`.
    let distance = length(frag.at.xy - frag.centre);
    let outside = smoothstep(frag.radius - 0.5, frag.radius + 0.5, distance);
    if outside <= 0.0 {
        discard;
    }
    return vec4(0.0, 0.0, 0.0, outside);
}
"#,
                        );
                        if let Some(c) = &cache {
                            c.put_csd_corners_shader(shader.clone());
                        }
                        shader
                    });
                let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("rounded corners"),
                    bind_group_layouts: &[],
                    immediate_size: 0,
                });
                let pipeline_cache = super::pipelines::cache::borrow_pipeline_cache(device);
                let pipeline = shader.create_render_pipeline(
                    device,
                    &crate::dxbc::RenderPipelineSpec {
                        label: Some("rounded corners"),
                        layout: Some(&pipeline_layout),
                        vertex_entry: Some("vs"),
                        vertex_buffers: &[Some(wgpu::VertexBufferLayout {
                            array_stride: stride,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &[
                                wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 0, shader_location: 0 },
                                wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 2 * vertex, shader_location: 1 },
                                wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32, offset: 4 * vertex, shader_location: 2 },
                            ],
                        })],
                        primitive: Default::default(),
                        fragment_entry: Some("fs"),
                        fragment_constants: &[],
                        targets: &[Some(wgpu::ColorTargetState {
                            format,
                            // The target's colour and alpha both times the arc's coverage: what the
                            // fragment keeps, and nothing where it is outside the arc.
                            blend: Some(wgpu::BlendState {
                                color: wgpu::BlendComponent {
                                    src_factor: wgpu::BlendFactor::Zero,
                                    dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                                    operation: wgpu::BlendOperation::Add,
                                },
                                alpha: wgpu::BlendComponent {
                                    src_factor: wgpu::BlendFactor::Zero,
                                    dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                                    operation: wgpu::BlendOperation::Add,
                                },
                            }),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                        cache: pipeline_cache.as_deref(),
                    },
                );
                super::pipelines::cache::note_pipeline_compiled(device);
                if let Some(c) = &cache {
                    c.put_csd_corners(format, pipeline.clone());
                }
                pipeline
            });
        let vertices = rune_staging::OwnedBuffer::from(device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rounded corners"),
            // Up to four corners, two triangles each, five values a vertex.
            size: 24 * stride,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }));
        Self { pipeline, format, vertices, prepared: None }
    }

    /// The format it draws into: a surface that changed its format needs another pass.
    pub fn format(&self) -> wgpu::TextureFormat { self.format }

    /// Whether it already clears `size` with `rounding`'s arcs.
    pub fn is_prepared_for(&self, size: (u32, u32), rounding: Rounding) -> bool { self.prepared == Some((rounding, size)) }

    /// Writes the corner squares of a `size` target for `rounding`: the bottom two, and the top
    /// two under a frame without a headerbar. A radius of zero draws nothing: production never
    /// asks for one (`window::surface::corners`).
    pub fn prepare(&mut self, queue: &wgpu::Queue, size: (u32, u32), rounding: Rounding) {
        if self.is_prepared_for(size, rounding) || !rounding.is_round() { return; }
        let (width, height) = (size.0.max(1) as f32, size.1.max(1) as f32);
        let radius = rounding.radius;
        // Up to four corners, six vertices each, five values a vertex: a fixed stack array, no heap.
        let mut vertices = [0.0f32; 24 * 5];
        let mut slots = vertices.as_chunks_mut::<5>().0.iter_mut();
        // Each corner's square runs from the arc's centre out to the window's edges, a radius
        // either way: the centres sit a radius in from the window's sides and from its foot (or
        // its head), and each square reaches left or right, and down or up, from there.
        for (centre, (side, rise)) in rounding.corners((width, height)) {
            for (u, v) in [(0., 0.), (1., 0.), (0., 1.), (1., 0.), (1., 1.), (0., 1.)] {
                let (x, y) = (centre.0 + side * u * radius, centre.1 + rise * v * radius);
                if let Some(slot) = slots.next() {
                    *slot = [
                        x / width * 2.0 - 1.0,
                        1.0 - y / height * 2.0,
                        centre.0,
                        centre.1,
                        radius,
                    ];
                }
            }
        }
        queue.write_buffer(&self.vertices, 0, bytemuck::cast_slice(vertices.as_slice()));
        self.prepared = Some((rounding, size));
    }

    /// Whether `prepare` has populated vertex data so `draw` / `draw_timed` will open a pass.
    #[inline]
    pub fn is_prepared(&self) -> bool {
        self.prepared.is_some()
    }

    /// Fades out what lies outside the arcs, leaving every other pixel of `target` as it was
    /// drawn: it is a premultiplied composition, before a straight-alpha surface converts it.
    pub fn draw(&self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        self.draw_timed(encoder, target, None);
    }

    /// Like draw, attaching optional render-pass GPU timestamp writes.
    pub fn draw_timed(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) {
        let Some((rounding, _)) = self.prepared else { return };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rounded corners"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.draw(0..if rounding.top { 24 } else { 12 }, 0..1);
    }
}

/// What [`CsdCorners`] does to a GPU frame, to the pixels a CPU frame just painted
/// (`rects`): outside the arcs of `rounding`'s corners (the bottom two, and the top two under a
/// frame without a headerbar) the frame composites nothing, and a pixel an arc crosses keeps the
/// arc's coverage of it.
#[cfg_attr(not(any(test, target_os = "linux")), allow(dead_code))]
pub fn clear_corners(bytes: &mut [u8], stride: usize, size: (u32, u32), rounding: Rounding, rects: &[[u32; 4]]) {
    let radius = rounding.radius;
    let reach = radius.ceil() as u32;
    let painted = |x: u32, y: u32| rects.iter().any(|r| x >= r[0] && x < r[2] && y >= r[1] && y < r[3]);
    for (centre, (side, rise)) in rounding.corners((size.0 as f32, size.1 as f32)) {
        let xs = if side < 0. { 0..reach.min(size.0) } else { size.0.saturating_sub(reach)..size.0 };
        let ys = if rise < 0. { 0..reach.min(size.1) } else { size.1.saturating_sub(reach)..size.1 };
        for y in ys {
            for x in xs.clone() {
                let at = (x as f32 + 0.5, y as f32 + 0.5);
                // The corner's square: from the arc's centre out to the window's edges.
                let inside = (at.0 - centre.0) * side >= 0. && (at.1 - centre.1) * rise >= 0.;
                if !inside || !painted(x, y) { continue; }
                let distance = ((at.0 - centre.0).powi(2) + (at.1 - centre.1).powi(2)).sqrt();
                let t = (distance - (radius - 0.5)).clamp(0., 1.);
                let keep = 1. - t * t * (3. - 2. * t);
                if keep >= 1. { continue; }
                let pixel = y as usize * stride + x as usize * 4;
                for byte in &mut bytes[pixel..pixel + 4] { *byte = (f32::from(*byte) * keep + 0.5) as u8; }
            }
        }
    }
}
