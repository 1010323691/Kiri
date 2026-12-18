pub mod linux {
    pub fn is_wayland_session() -> bool {
        std::env::var_os("WAYLAND_DISPLAY").is_some_and(|display| !display.is_empty())
            || std::env::var_os("WAYLAND_SOCKET").is_some_and(|socket| !socket.is_empty())
            || std::env::var("XDG_SESSION_TYPE")
                .is_ok_and(|session| session.eq_ignore_ascii_case("wayland"))
    }
}
