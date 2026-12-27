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
    // Window glass: wallpaper alone, the client layer (premultiplied) and
    // each window's glass.
    glass: Option<(&leafy_render::png::Image, &leafy_render::png::Image, &[crate::window_glass::Pane])>,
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
    // The recents thumbnail shaders must compile on the same GL.
    let thumbs = crate::thumbs::ThumbPrograms::new(&mut renderer).map_err(|e| format!("thumbnail shaders: {e}"))?;
    let damage = Rectangle::from_size(size);
    let src = Rectangle::<f64, smithay::utils::Buffer>::from_size(Size::from((w as f64, h as f64)));
    let mut win = None;
    if let Some((wall, layer, panes)) = glass {
        let wall_tex = renderer.import_memory(&wall.rgba, Fourcc::Abgr8888, Size::from((w, h)), false)?;
        let layer_tex = renderer.import_memory(&layer.rgba, Fourcc::Abgr8888, Size::from((w, h)), false)?;
        let program = crate::window_glass::WindowGlass::new(&mut renderer)?;
        let mut blur = crate::window_glass::WallBlur::default();
        blur.update(&mut renderer, (w, h), Some("preview".into()), 0, Color32F::new(0.0, 0.0, 0.0, 1.0), |f, _s, d| {
            f.render_texture_from_to(&wall_tex, src, d, &[Rectangle::from_size(d.size)], &[], Transform::Normal, 1.0, None, &[])?;
            Ok(())
        })?;
        win = Some((wall_tex, layer_tex, program, blur, panes));
    }
    chain.compose(&mut renderer, Color32F::new(0.0, 0.0, 0.0, 1.0), true, |f| {
        if let Some((wall_tex, layer_tex, program, blur, panes)) = &win {
            f.render_texture_from_to(wall_tex, src, damage, &[damage], &[], Transform::Normal, 1.0, None, &[])?;
            for pane in panes.iter() {
                program.draw(f, blur, (w, h), pane)?;
            }
            f.render_texture_from_to(layer_tex, src, damage, &[damage], &[], Transform::Normal, 1.0, None, &[])?;
            return Ok(());
        }
        f.render_texture_from_to(&bg_tex, src, damage, &[damage], &[], Transform::Normal, 1.0, None, &[])?;
        // LEAFY_GPU_FAKEWIN=1: pretend the left client is a bright white window
        // (what GTK/Firefox look like) to check frames and glass over it.
        if std::env::var_os("LEAFY_GPU_FAKEWIN").is_some() {
            let r = Rectangle::<i32, smithay::utils::Physical>::new((44, 104).into(), (730, 474).into());
            f.draw_solid(r, &[r], Color32F::new(0.97, 0.97, 0.97, 1.0))?;
        }
        Ok(())
    })?;
    let _ = (&bd_tex, blurred);
    {
        let mut fb = renderer.bind(&mut target)?;
        let mut frame = renderer.render(&mut fb, size, Transform::Normal)?;
        frame.clear(Color32F::new(0.0, 0.0, 0.0, 1.0), &[damage])?;
        frame.render_texture_from_to(&chain.a, src, damage, &[damage], &[], Transform::Normal, 1.0, None, &[])?;
        crate::draw_gpu_shell(&mut frame, &mut gpu, scene, atlas, (w, h), Some(chain.tex_d.tex_id()))?;
        // `LEAFY_GPU_THUMB_TEST=1`: the whole picture shrunk into a card at
        // the bottom right through the thumbnail shader; its corners must be
        // round and the picture upright.
        if std::env::var_os("LEAFY_GPU_THUMB_TEST").is_some() {
            let card = leafy_core::layout::Rect::new(1240.0, 640.0, 320.0, 180.0);
            let dst = Rectangle::<i32, smithay::utils::Physical>::new((1240, 640).into(), (320, 180).into());
            thumbs.selftest(&mut frame, &bg_tex, src, dst, card, 40.0)?;
        }
        // Smithay must still draw correctly after the shell (state restored):
        // a marker square at the top-left corner.
        frame.draw_solid(
            Rectangle::<i32, smithay::utils::Physical>::new((4, 4).into(), (24, 24).into()),
            &[Rectangle::<i32, smithay::utils::Physical>::new((4, 4).into(), (24, 24).into())],
            Color32F::new(1.0, 0.0, 1.0, 1.0),
        )?;
        let _ = frame.finish();
    }
    // `LEAFY_GPU_DUMP_BD=path.png`: the blurred backdrop the glass samples.
    if let Some(dump) = std::env::var_os("LEAFY_GPU_DUMP_BD") {
        let (dw, dh) = chain.d;
        let fb = renderer.bind(&mut chain.tex_d)?;
        let mapping = renderer.copy_framebuffer(&fb, Rectangle::from_size(Size::from((dw, dh))), Fourcc::Abgr8888)?;
        let bytes = renderer.map_texture(&mapping)?.to_vec();
        let mut c = leafy_render::software::Canvas::new(dw as u32, dh as u32);
        let n = c.pixels.len().min(bytes.len());
        c.pixels[..n].copy_from_slice(&bytes[..n]);
        let _ = std::fs::write(dump, c.to_png());
    }
    let fb = renderer.bind(&mut target)?;
    let mapping = renderer.copy_framebuffer(&fb, Rectangle::from_size(Size::from((w, h))), Fourcc::Abgr8888)?;
    let bytes = renderer.map_texture(&mapping)?.to_vec();
    Ok(bytes)
}
