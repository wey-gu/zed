// Offscreen integration test. No HWND, clipboard or interactive desktop required.
use super::*;
use windows::Win32::Foundation::HMODULE;

fn device(driver: D3D_DRIVER_TYPE) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut gpu = None;
    let mut ctx = None;
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut gpu),
            None,
            Some(&mut ctx),
        )?;
    }
    Ok((gpu.unwrap(), ctx.unwrap()))
}

fn texture(device: &ID3D11Device, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D> {
    let mut t = None;
    unsafe {
        device.CreateTexture2D(desc, None, Some(&mut t))?;
    }
    Ok(t.unwrap())
}

fn target(device: &ID3D11Device, t: &ID3D11Texture2D) -> Result<ID3D11RenderTargetView> {
    let mut view = None;
    unsafe {
        device.CreateRenderTargetView(t, None, Some(&mut view))?;
    }
    Ok(view.unwrap())
}

#[::core::prelude::v1::test]
fn warp_scene() -> Result<()> {
    verify(D3D_DRIVER_TYPE_WARP, false)
}

#[::core::prelude::v1::test]
#[ignore = "requires an accessible hardware adapter"]
fn hardware_scene() -> Result<()> {
    verify(D3D_DRIVER_TYPE_HARDWARE, false)
}

#[::core::prelude::v1::test]
#[ignore = "requires two devices on one hardware adapter"]
fn shared_hardware_scene() -> Result<()> {
    verify(D3D_DRIVER_TYPE_HARDWARE, true)
}

// Preserve positive WAIT_TIMEOUT and WAIT_ABANDONED status codes. The
// windows-rs Result<()> wrapper collapses these into success.
fn try_acquire(mutex: &IDXGIKeyedMutex, key: u64) -> Result<bool> {
    let status = unsafe { (mutex.vtable().AcquireSync)(mutex.as_raw(), key, 0) };
    match status.0 {
        0 => Ok(true),
        258 => Ok(false),
        _ => anyhow::bail!("invalid resource ownership: {status:?}"),
    }
}

fn verify(driver: D3D_DRIVER_TYPE, shared: bool) -> Result<()> {
    let (gpu, ctx) = device(driver)?;
    let desc = D3D11_TEXTURE2D_DESC {
        Width: 32,
        Height: 32,
        ArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Format: RENDER_TARGET_FORMAT,
        BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
        ..Default::default()
    };
    let output = texture(
        &gpu,
        &D3D11_TEXTURE2D_DESC {
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..desc
        },
    )?;
    assert!(D3d11Surface::new(&output).is_none());
    let out = target(&gpu, &output)?;
    let globals = DirectXGlobalElements::new(&gpu)?;
    let mut pipes = DirectXRenderPipelines::new(&gpu)?;
    let global = globals.global_params_buffer.as_ref().unwrap();
    update_buffer(
        &ctx,
        global,
        &[GlobalParams {
            viewport_size: [32., 32.],
            ..Default::default()
        }],
    )?;
    set_rasterizer_state(&gpu, &ctx)?;
    let (producer, source_ctx) = if shared {
        device(driver)?
    } else {
        (gpu.clone(), ctx.clone())
    };
    let input = texture(
        &producer,
        &D3D11_TEXTURE2D_DESC {
            MiscFlags: if shared {
                D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0 as u32
            } else {
                0
            },
            ..desc
        },
    )?;
    let (source, handoff) = if shared {
        let handle = unsafe { input.cast::<IDXGIResource>()?.GetSharedHandle()? };
        let mut opened: Option<ID3D11Texture2D> = None;
        unsafe {
            gpu.OpenSharedResource(handle, &mut opened)?;
        }
        let opened = opened.unwrap();
        let write = input.cast::<IDXGIKeyedMutex>()?;
        let read = opened.cast::<IDXGIKeyedMutex>()?;
        assert!(try_acquire(&write, 0)?);
        assert!(!try_acquire(&read, 1)?);
        (opened, Some((write, read)))
    } else {
        (input.clone(), None)
    };
    unsafe {
        source_ctx.ClearRenderTargetView(&target(&producer, &input)?, &[1., 0., 0., 1.]);
    }
    if let Some((write, read)) = &handoff {
        unsafe {
            write.ReleaseSync(1)?;
        }
        assert!(try_acquire(read, 1)?);
    }
    let surface = if let Some((write, read)) = &handoff {
        let frame = D3d11Surface::snapshot(&gpu, &source).unwrap();
        unsafe {
            read.ReleaseSync(0)?;
        }
        assert!(try_acquire(write, 0)?);
        // Immediately overwrite the producer with green. The replay must
        // still show the original red under the GPUI overlay.
        unsafe {
            source_ctx.ClearRenderTargetView(&target(&producer, &input)?, &[0., 1., 0., 1.]);
            write.ReleaseSync(1)?;
        }
        frame
    } else {
        D3d11Surface::new(&source).unwrap()
    };
    assert!(surface.view_on(&device(D3D_DRIVER_TYPE_WARP)?.0).is_none());
    drop(source);
    unsafe {
        ctx.ClearRenderTargetView(&out, &[0., 0., 1., 0.]);
        ctx.OMSetRenderTargets(Some(&[Some(out)]), None);
        ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
            Width: 32.,
            Height: 32.,
            MaxDepth: 1.,
            ..Default::default()
        }]));
        ctx.VSSetConstantBuffers(
            0,
            Some(&[Some(global.clone()), globals.batch_params_buffer.clone()]),
        );
        ctx.PSSetConstantBuffers(0, Some(&[Some(global.clone())]));
    }
    drop(input);
    let rect = |x, y, w, h| {
        Bounds::new(
            point(ScaledPixels(x), ScaledPixels(y)),
            size(ScaledPixels(w), ScaledPixels(h)),
        )
    };
    let mut scene = Scene::default();
    scene.insert_primitive(PaintSurface {
        order: 0,
        bounds: rect(0., 0., 32., 32.),
        content_mask: ContentMask {
            bounds: rect(0., 0., 24., 32.),
        },
        opacity: 0.5,
        corner_radii: Corners::all(ScaledPixels(9.)),
        texture: surface,
    });
    scene.insert_primitive(Quad {
        bounds: rect(12., 12., 8., 8.),
        content_mask: ContentMask {
            bounds: rect(0., 0., 32., 32.),
        },
        background: rgb(0x00ff00).into(),
        ..Default::default()
    });
    let mut replay = Scene::default();
    replay.replay(0..scene.len(), &scene);
    drop(scene);
    let mut scene = replay;
    scene.finish();
    pipes
        .quad_pipeline
        .update_buffer(&gpu, &ctx, &scene.quads)?;
    for batch in scene.batches() {
        match batch {
            PrimitiveBatch::Surfaces(r) => {
                pipes.draw_external(&gpu, &ctx, &globals, &scene.surfaces[r])?
            }
            PrimitiveBatch::Quads(r) => pipes.quad_pipeline.draw_range(
                &ctx,
                globals.batch_params_buffer.as_ref().unwrap(),
                r.start as u32,
                r.len() as u32,
            )?,
            _ => unreachable!(),
        }
    }
    // Only the test oracle reads back the composed output.
    let staging = texture(
        &gpu,
        &D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..desc
        },
    )?;
    let mut data = D3D11_MAPPED_SUBRESOURCE::default();
    unsafe {
        ctx.OMSetRenderTargets(None, None);
        ctx.CopyResource(&staging, &output);
        ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut data))?;
    }
    let pixel = |x: usize, y: usize| unsafe {
        data.pData
            .cast::<u8>()
            .add(y * data.RowPitch as usize + x * 4)
            .cast::<[u8; 4]>()
            .read()
    };
    let pixels = [pixel(0, 0), pixel(29, 16), pixel(7, 16), pixel(16, 16)];
    unsafe { ctx.Unmap(&staging, 0) };
    eprintln!("corner, clip, blend, overlay BGRA: {pixels:?}");
    assert_eq!(pixels[0], [255, 0, 0, 0]);
    assert_eq!(pixels[1], pixels[0]);
    assert!(
        pixels[2]
            .iter()
            .zip([128u8, 0, 128, 128])
            .all(|(v, e)| v.abs_diff(e) <= 1)
    );
    assert_eq!(pixels[3], [0, 255, 0, 255]);
    Ok(())
}

#[::core::prelude::v1::test]
#[ignore = "manual hardware transfer comparison"]
fn transfer_cost() -> Result<()> {
    let (gpu, ctx) = device(D3D_DRIVER_TYPE_HARDWARE)?;
    let adapter: IDXGIDevice = gpu.cast()?;
    let adapter = unsafe { adapter.GetAdapter()?.GetDesc()? };
    let end = adapter
        .Description
        .iter()
        .position(|v| *v == 0)
        .unwrap_or(adapter.Description.len());
    eprintln!(
        "adapter {}",
        String::from_utf16_lossy(&adapter.Description[..end])
    );
    for (width, height) in [(1280, 720), (1920, 1080), (3840, 2160)] {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            ArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Format: RENDER_TARGET_FORMAT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            ..Default::default()
        };
        let src = texture(&gpu, &desc)?;
        let dst = texture(&gpu, &desc)?;
        let view = target(&gpu, &src)?;
        let read = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..desc
        };
        let staging = texture(&gpu, &read)?;
        let fence = texture(
            &gpu,
            &D3D11_TEXTURE2D_DESC {
                Width: 1,
                Height: 1,
                ..read
            },
        )?;
        let region = D3D11_BOX {
            right: 1,
            bottom: 1,
            back: 1,
            ..Default::default()
        };
        let mut samples = [Vec::new(), Vec::new()];
        for n in 0..110 {
            for path in [n % 2, 1 - n % 2] {
                let now = std::time::Instant::now();
                let red = (n % 2) as u8;
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                // Same clear and one-pixel completion fence on both paths.
                // The CPU route avoids an extra Vec copy by using RowPitch.
                unsafe {
                    ctx.ClearRenderTargetView(&view, &[red as f32, 0., 0., 1.]);
                    if path == 0 {
                        ctx.CopyResource(&staging, &src);
                        ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
                        ctx.UpdateSubresource(&dst, 0, None, mapped.pData, mapped.RowPitch, 0);
                        ctx.Unmap(&staging, 0);
                    } else {
                        ctx.CopyResource(&dst, &src);
                    }
                    ctx.CopySubresourceRegion(&fence, 0, 0, 0, 0, &dst, 0, Some(&region));
                    ctx.Map(&fence, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
                    let actual = *mapped.pData.cast::<u8>().add(2);
                    ctx.Unmap(&fence, 0);
                    assert_eq!(actual, red * 255);
                }
                if n >= 10 {
                    samples[path].push(now.elapsed().as_micros());
                }
            }
        }
        for (which, mut values) in ["staging + upload", "GPU copy"].into_iter().zip(samples) {
            values.sort_unstable();
            eprintln!(
                "{width}x{height} {which} us median={} p95={}",
                values[49], values[94]
            );
        }
    }
    Ok(())
}
