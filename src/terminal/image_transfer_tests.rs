use super::*;
fn term() -> Terminal {
    let mut t = Terminal::for_test(40, 10);
    t.set_cell_size(8, 16);
    t
}
fn feed(t: &mut Terminal, bytes: &[u8]) {
    t.read_buf[..bytes.len()].copy_from_slice(bytes);
    t.pending_output = 0..bytes.len();
    while t.has_buffered_output() { t.process_pty_output(bytes.len().max(1)).unwrap(); }
}
fn replies(t: &Terminal) -> Vec<String> { std::mem::take(&mut *t.kitty_replies.borrow_mut()) }

#[test]
fn animation_frames_evict_older_images_instead_of_failing() {
    let mut t = term();
    // Reserved but untouched capacity counts toward the quota.
    let old = Vec::with_capacity(MAX_TOTAL_IMAGE_BYTES - 5 * 1024 * 1024);
    t.images.insert(TerminalImage::new(1, 1, 1, old));
    feed(&mut t, b"\x1b_Ga=T,i=2,f=24,s=1000,v=1000;AAAA\x1b\\");
    assert!(t.images.contains(1) && t.images.contains(2));
    replies(&t);
    feed(&mut t, b"\x1b_Ga=f,i=2,f=24,s=1,v=1,z=50;/wAA\x1b\\");
    assert_eq!(replies(&t), ["\x1b_Gi=2,r=2;OK\x1b\\"]);
    assert_eq!(t.images.get(2).unwrap().total_frames(), 2);
    assert!(!t.images.contains(1));
    assert_eq!(t.images.total_bytes, 8_000_000);
}

#[test]
fn a_batch_of_new_images_evicts_the_oldest_not_each_other() {
    for sixel in [false, true] {
        let mut t = term();
        for id in 1..=MAX_IMAGE_COUNT {
            feed(&mut t, format!("\x1b_Ga=T,i={id},f=24,s=1,v=1,q=2;/wAA\x1b\\\r\n").as_bytes());
        }
        let last = *t.images.images.keys().max().unwrap();
        assert_eq!(last as usize, MAX_IMAGE_COUNT);
        if sixel {
            feed(&mut t, &b"\x1bP0;1q#1~\x1b\\\r\n".repeat(3));
            assert_eq!(t.images.unnamed.len(), 3);
        } else {
            let batch: String = (1001..1004)
                .map(|id| format!("\x1b_Ga=T,i={id},f=24,s=1,v=1,q=2;/wAA\x1b\\\r\n")).collect();
            feed(&mut t, batch.as_bytes());
            assert!((1001..1004).all(|id| t.images.contains(id) && t.grid.references_image(id)));
        }
        assert!((1..4).all(|id| !t.images.contains(id)));
    }
}

#[test]
fn a_new_command_replaces_an_interrupted_transfer() {
    let cut: &[u8] = b"\x1b_Ga=T,i=3,f=24,s=10,v=10,m=1;AAAA\x1b\\";
    // Support probes, sent by icat before every image.
    for (probe, reply) in [
        ("a=q,i=31,s=1,v=1,f=24;AAAA", "\x1b_Gi=31;OK\x1b\\"),
        ("a=q,i=32,s=1,v=1,f=24,t=s;L25vbmU=", "\x1b_Gi=32;EBADF:Failed to read image file\x1b\\"),
    ] {
        let mut t = term();
        feed(&mut t, cut);
        feed(&mut t, format!("\x1b_G{probe}\x1b\\").as_bytes());
        assert_eq!(replies(&t), [reply]);
    }
    // mpv sets m=1 on every shared memory frame.
    let mut t = term();
    feed(&mut t, cut);
    feed(&mut t, b"\x1b_Ga=T,f=24,s=1,v=1,t=s,m=1;L25vbmU=\x1b\\");
    assert!(t.kitty_decoder.is_none());
    // Another image ID, and any new image once the old transfer expired.
    for (expired, id, header) in [
        (false, 5, "a=T,i=5"),
        (false, 5, "m=0,a=T,i=5"),
        (false, 5, "i=5"),
        (true, 3, "a=T,i=3"),
    ] {
        let mut t = term();
        feed(&mut t, cut);
        if expired {
            t.kitty_decoder.as_mut().unwrap().expire(std::time::Instant::now() + std::time::Duration::from_secs(61));
        }
        feed(&mut t, format!("\x1b_G{header},f=24,s=1,v=1;/wAA\x1b\\").as_bytes());
        assert_eq!(replies(&t), [format!("\x1b_Gi={id};OK\x1b\\")], "{header}");
        assert_eq!(t.images.get(id).unwrap().data, [255, 0, 0, 255]);
    }
    // Chunks repeating the header still belong to one transfer.
    let mut t = term();
    for (more, data) in [(1, "/wAA"), (0, "AP8A")] {
        feed(&mut t, format!("\x1b_Gm={more},a=T,i=3,f=24,s=2,v=1;{data}\x1b\\").as_bytes());
    }
    assert_eq!(t.images.get(3).unwrap().data, [255, 0, 0, 255, 0, 255, 0, 255]);
}

#[test]
fn querying_a_medium_keeps_the_direct_transfer_in_progress() {
    let mut t = term();
    feed(&mut t, b"\x1b_Ga=t,i=4,f=24,s=2,v=1,m=1;/wAA\x1b\\");
    feed(&mut t, b"\x1b_Ga=q,i=31,e=t,t=s\x1b\\");
    assert_eq!(replies(&t), ["\x1b_Gi=31,e=t,t=s;OK\x1b\\"]);
    feed(&mut t, b"\x1b_Gm=0;AP8A\x1b\\");
    assert_eq!(replies(&t), ["\x1b_Gi=4;OK\x1b\\"]);
    assert_eq!(t.images.get(4).unwrap().data, [255, 0, 0, 255, 0, 255, 0, 255]);
}

#[test]
fn large_direct_images_decode_off_the_display_thread() {
    use image::ImageEncoder;
    let mut seed = 1u32;
    let pixels: Vec<u8> = (0..400 * 300 * 3)
        .map(|_| { seed = seed.wrapping_mul(1664525).wrapping_add(1013904223); (seed >> 24) as u8 })
        .collect();
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(&pixels, 400, 300, image::ColorType::Rgb8).unwrap();
    let mut t = term();
    t.apc_buffer = b"Ga=T,i=4,f=100;".to_vec();
    t.apc_buffer.extend(base64_simd::STANDARD.encode_to_string(&png).into_bytes());
    t.process_apc();
    assert!(t.file_pending());
    feed(&mut t, b"");
    assert_eq!(replies(&t), ["\x1b_Gi=4;OK\x1b\\"]);
    assert_eq!(t.images.get(4).unwrap().data[..4], [pixels[0], pixels[1], pixels[2], 255]);
}

#[test]
fn delete_all_keeps_images_in_scrollback() {
    for target in ["", ",d=a", ",d=A"] {
        let mut t = term();
        feed(&mut t, b"\x1b_Ga=T,i=1,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, &b"\r\n".repeat(12));
        feed(&mut t, b"\x1b_Ga=T,i=2,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, format!("\x1b_Ga=d{target}\x1b\\").as_bytes());
        assert!(t.images.contains(1) && t.grid.references_image(1), "{target}");
        assert!(!t.grid.references_image(2), "{target}");
        assert_eq!(t.images.contains(2), target != ",d=A");
    }
}
