use super::*;
use crate::platform::{NativeThumbnails, Rect, ThumbSpec, ThumbStyle, Thumbnails};
use x11rb::{
    COPY_DEPTH_FROM_PARENT,
    protocol::{
        Event,
        xproto::{ChangeWindowAttributesAux, CreateWindowAux, ImageFormat, PropMode},
    },
    wrapper::ConnectionExt as _,
};

#[test]
#[ignore = "requires a dedicated Xvfb server; test owns the root window properties"]
fn ordinary_x11_windows() -> Result<(), Box<dyn std::error::Error>> {
    let native = Native::open()?;
    let (wm, screen) = x11rb::connect(None)?;
    let root = wm.setup().roots[screen].root;
    let mut ids = Vec::new();
    for color in [0x00ff0000, 0x000000ff] {
        let id = wm.generate_id()?;
        wm.create_window(
            COPY_DEPTH_FROM_PARENT,
            id,
            root,
            20,
            20,
            100,
            50,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new().background_pixel(color),
        )?
        .check()?;
        wm.change_property8(
            PropMode::REPLACE,
            id,
            native.atoms.name,
            native.atoms.utf8,
            b"Ordinary Test Window",
        )?
        .check()?;
        wm.map_window(id)?.check()?;
        ids.push(id);
    }
    let set_root = |atom, ty, values: &[u32]| {
        wm.change_property32(PropMode::REPLACE, root, atom, ty, values)?
            .check()?;
        Ok::<_, Box<dyn std::error::Error>>(())
    };
    set_root(native.atoms.clients, AtomEnum::WINDOW, &ids)?;
    set_root(native.atoms.active, AtomEnum::WINDOW, &ids[1..])?;
    set_root(
        native.atoms.supported,
        AtomEnum::ATOM,
        &[native.atoms.active],
    )?;
    wm.change_window_attributes(
        root,
        &ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_REDIRECT),
    )?
    .check()?;

    let windows = native.windows()?;
    assert_eq!(windows.len(), 2);
    assert_eq!(windows[0].title, windows[1].title);
    assert!(!windows[0].active && windows[1].active);

    for (action, message, value) in [
        (Action::Focus, native.atoms.active, 2),
        (Action::Minimize, native.atoms.change_state, 3),
    ] {
        native.act(windows[0].id, action)?;
        let event = wm.poll_for_event()?.ok_or("Missing WM request")?;
        let Event::ClientMessage(event) = event else {
            panic!("Expected window-state request")
        };
        assert_eq!(event.window, ids[0]);
        assert_eq!(event.type_, message);
        assert_eq!(event.data.as_data32()[0], value);
    }
    // The red window is fully covered by the blue one; its live thumbnail must still show red.
    let mut thumbnails = NativeThumbnails::open(std::sync::Arc::new(|| {}))?;
    let rect = Rect {
        x: 300,
        y: 300,
        width: 50,
        height: 25,
    };
    thumbnails.sync(
        &[ThumbSpec {
            id: windows[0].id,
            label: String::new(),
            rect,
            active: false,
            minimized: false,
        }],
        ThumbStyle {
            opacity: 100,
            show_label: false,
            highlight_active: false,
            highlight_rgb: [0; 3],
            highlight_width: 0,
            locked: false,
            max_fps: 60,
        },
    );
    let mut pixel = Vec::new();
    for _ in 0..50 {
        std::thread::sleep(std::time::Duration::from_millis(40));
        let image = wm
            .get_image(ImageFormat::Z_PIXMAP, root, 320, 310, 1, 1, !0)?
            .reply()?;
        pixel = image.data[..3].to_vec();
        if pixel == [0, 0, 255] {
            break;
        }
    }
    assert_eq!(
        pixel,
        [0, 0, 255],
        "thumbnail should show the obscured red window"
    );
    drop(thumbnails);

    wm.change_property8(
        PropMode::REPLACE,
        ids[0],
        native.atoms.name,
        native.atoms.utf8,
        b"Unrelated Window",
    )?
    .check()?;
    assert!(
        native
            .windows()?
            .iter()
            .any(|w| w.id == windows[0].id && w.title == "Unrelated Window")
    );
    wm.destroy_window(ids[0])?.check()?;
    assert_eq!(native.windows()?.len(), 1);
    assert!(native.act(windows[0].id, Action::Focus).is_err());
    Ok(())
}
