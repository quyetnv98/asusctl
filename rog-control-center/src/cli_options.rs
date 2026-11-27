use argh::FromArgs;

#[derive(Default, FromArgs)]
/// ROG Control Center
pub struct CliStart {
    /// start fullscreen, if used the option is saved
    #[argh(switch)]
    pub fullscreen: bool,
    /// fullscreen width
    #[argh(option, default = "0")]
    pub width_fullscreen: u32,
    /// fullscreen height
    #[argh(option, default = "0")]
    pub height_fullscreen: u32,
    /// start windowed, if used the option is saved
    #[argh(switch)]
    pub windowed: bool,
    /// show program version number
    #[argh(switch)]
    pub version: bool,
    /// start in background (UI closed)
    #[argh(switch)]
    pub background: bool,
    /// indicate that the app was launched via autostart
    #[argh(switch)]
    pub autostart: bool,
    /// show the window, or hide it if it is already shown (bind the ROG key
    /// to `rog-control-center --toggle` in the desktop's shortcut settings)
    #[argh(switch)]
    pub toggle: bool,
}
