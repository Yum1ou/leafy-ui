//! Headless check of the GPU shell renderer on a surfaceless EGL context
//! (Mesa llvmpipe works). `LEAFY_GPU_PNG=path leafyui --preview=…` renders the
//! preview scene with the GPU and writes it next to the CPU render, so both
//! can be compared without a monitor.

use smithay::backend::allocator::Fourcc;
use smithay::backend::egl::{native::EGLSurfacelessDisplay, EGLContext, EGLDisplay};
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::renderer::{Bind, Color32F, ExportMem, Frame, ImportMem, Offscreen, Renderer};
use smithay::utils::{Rectangle, Size, Transform};

pub fn render(
    scene: &leafy_render::Scene,
    atlas: &mut leafy_render::atlas::Atlas,
    background: &leafy_render::png::Image,
    blurred: &leafy_render::png::Image,
    flip: f32,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let display = unsafe { EGLDisplay::new(EGLSurfacelessDisplay)? };
    let context = EGLContext::new(&display)?;
    let mut renderer = unsafe { GlesRenderer::new(context)? };
    let (w, h) = (background.width as i32, background.height as i32);
    let size: Size<i32, smithay::utils::Physical> = Size::from((w, h));
    let bg_tex = renderer.import_memory(&background.rgba, Fourcc::Abgr8888, Size::from((w, h)), false)?;
    let bd_tex = renderer.import_memory(
        &blurred.rgba,
        Fourcc::Abgr8888,
        Size::from((blurred.width as i32, blurred.height as i32)),
        false,
    )?;
    let mut target = Offscreen::<smithay::backend::renderer::gles::GlesTexture>::create_buffer(
        &mut renderer,
        Fourcc::Abgr8888,
        Size::from((w, h)),
    )?;
    if std::env::var_os("LEAFY_GPU_DEBUG").is_some() {
        let nz = atlas.pixels().iter().filter(|b| **b > 0).count();
        let texts = scene.cmds.iter().filter(|c| matches!(c, leafy_render::Cmd::Text(_))).count();
        eprintln!("atlas {}x{} nonzero {} full_upload {} dirty {:?}; text cmds {}; first text vert {:?}", atlas.width(), atlas.height(), nz, atlas.full_upload, atlas.dirty, texts, scene.cmds.iter().find_map(|c| if let leafy_render::Cmd::Text(t) = c { scene.vertices.get(t.first as usize).copied() } else { None }));
    }
    if std::env::var_os("LEAFY_GPU_DEBUG").is_some() {
        if let Some(t) = scene.cmds.iter().find_map(|c| if let leafy_render::Cmd::Text(t) = c { Some(*t) } else { None }) {
            for v in &scene.vertices[t.first as usize..(t.first as usize + 8).min(scene.vertices.len())] { eprintln!("v pos {:?} uv {:?}", v.pos, v.uv); }
        }
    }
    let mut gpu = renderer.with_context(|gl| crate::gpu_shell::GpuShell::new(gl))??;
    gpu.flip = flip;
    // The real blur chain (same code the backends run).
    let mut chain = crate::GlassBlur::new(&mut renderer, w, h)?;
    let damage = Rectangle::from_size(size);
    let src = Rectangle::<f64, smithay::utils::Buffer>::from_size(Size::from((w as f64, h as f64)));
    chain.compose(&mut renderer, Color32F::new(0.0, 0.0, 0.0, 1.0), |f| {
        f.render_texture_from_to(&bg_tex, src, damage, &[damage], &[], Transform::Normal, 1.0, None, &[])?;
        Ok(())
    })?;
    let _ = (&bd_tex, blurred);
    {
        let mut fb = renderer.bind(&mut target)?;
        let mut frame = renderer.render(&mut fb, size, Transform::Normal)?;
        frame.clear(Color32F::new(0.0, 0.0, 0.0, 1.0), &[damage])?;
        frame.render_texture_from_to(&chain.a, src, damage, &[damage], &[], Transform::Normal, 1.0, None, &[])?;
        crate::draw_gpu_shell(&mut frame, &mut gpu, scene, atlas, (w, h), Some(chain.tex_d.tex_id()))?;
        // Smithay must still draw correctly after the shell (state restored):
        // a marker square at the top-left corner.
        frame.draw_solid(
            Rectangle::<i32, smithay::utils::Physical>::new((4, 4).into(), (24, 24).into()),
            &[Rectangle::<i32, smithay::utils::Physical>::new((4, 4).into(), (24, 24).into())],
            Color32F::new(1.0, 0.0, 1.0, 1.0),
        )?;
        let _ = frame.finish();
    }
    let fb = renderer.bind(&mut target)?;
    let mapping = renderer.copy_framebuffer(&fb, Rectangle::from_size(Size::from((w, h))), Fourcc::Abgr8888)?;
    let bytes = renderer.map_texture(&mapping)?.to_vec();
    Ok(bytes)
}
