use super::*;
use x11rb::{
    COPY_DEPTH_FROM_PARENT,
    protocol::{
        Event,
        xproto::{ChangeWindowAttributesAux, CreateWindowAux, PropMode},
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

    // The blue window completely covers the red one. Simulate a compositing WM.
    wm.composite_query_version(0, 4)?.reply()?;
    for &id in &ids {
        wm.composite_redirect_window(id, Redirect::AUTOMATIC)?
            .check()?;
        wm.clear_area(false, id, 0, 0, 0, 0)?.check()?;
    }
    for (window, color) in windows.iter().zip([[255, 0, 0, 255], [0, 0, 255, 255]]) {
        let image = native.preview(window.id, &window.title)?;
        assert_eq!(image.size, [100, 50]);
        assert_eq!(image.rgba[0..4], color);
    }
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
    wm.change_property8(
        PropMode::REPLACE,
        ids[0],
        native.atoms.name,
        native.atoms.utf8,
        b"Unrelated Window",
    )?
    .check()?;
    assert!(native.preview(windows[0].id, &windows[0].title).is_err());
    wm.destroy_window(ids[0])?.check()?;
    assert_eq!(native.windows()?.len(), 1);
    assert!(native.act(windows[0].id, Action::Focus).is_err());
    Ok(())
}
