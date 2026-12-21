//! Typed Workspace command vocabulary and context policy.
//!
//! GTK actions, accelerators, buttons and menus are adapters. They name an
//! [`Action`]; this module decides whether it is currently available and
//! resolves contextual actions to one concrete [`Command`] without touching
//! widgets. Keeping this layer pure makes Viewer and future Explorer policy
//! testable without constructing a GTK window.

use crate::player::{AudioChoice, SubtitleChoice};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Action {
    OpenFile,
    OpenFolder,
    ShowInFiles,
    OpenWith,
    Right,
    Left,
    Up,
    Down,
    Next,
    Previous,
    First,
    Last,
    PlayPause,
    SeekBack,
    SeekForward,
    SpeedDown,
    SpeedUp,
    SpeedReset,
    Mute,
    SubtitleOpen,
    SubtitleToggle,
    SubtitleCycle,
    VolumeUp,
    VolumeDown,
    ZoomIn,
    ZoomOut,
    ZoomFit,
    ZoomActual,
    ZoomToggle,
    RotateClockwise,
    RotateCounterclockwise,
    Markup,
    MarkupBox,
    MarkupArrow,
    MarkupCopy,
    MarkupClear,
    Save,
    Trash,
    Undo,
    Fullscreen,
    Help,
    Close,
    Escape,
    SubtitleSelect,
    AudioSelect,
    SpeedSet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Media {
    Empty,
    Loading,
    Image { markup_available: bool },
    AnimatedImage,
    Video,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct WorkspaceState {
    pub media: Media,
    pub has_navigation: bool,
    pub can_handoff: bool,
    pub can_trash: bool,
    pub pannable: bool,
    pub marking: bool,
    pub markup_draft: bool,
    pub markup_shapes: bool,
    pub markup_can_copy: bool,
    pub markup_can_undo: bool,
    pub can_save: bool,
    pub can_undo_trash: bool,
    pub help_visible: bool,
    pub fullscreen: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Backward,
    Forward,
}

impl Step {
    pub(super) const fn sign(self) -> i8 {
        match self {
            Self::Backward => -1,
            Self::Forward => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PanDirection {
    Right,
    Left,
    Up,
    Down,
}

impl PanDirection {
    pub(super) const fn delta(self) -> (i32, i32) {
        match self {
            Self::Right => (1, 0),
            Self::Left => (-1, 0),
            Self::Up => (0, -1),
            Self::Down => (0, 1),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum QuarterTurn {
    Clockwise,
    Counterclockwise,
}

impl QuarterTurn {
    pub(super) const fn count(self) -> i8 {
        match self {
            Self::Clockwise => 1,
            Self::Counterclockwise => -1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct PlaybackRate(f64);

impl PlaybackRate {
    fn new(rate: f64) -> Option<Self> {
        crate::player::PLAYBACK_RATES
            .contains(&rate)
            .then_some(Self(rate))
    }

    pub(super) const fn get(self) -> f64 {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Command {
    OpenFile,
    OpenFolder,
    ShowInFiles,
    OpenWith,
    Pan(PanDirection),
    Next,
    Previous,
    First,
    Last,
    TogglePlayback,
    ToggleAnimation,
    Seek(Step),
    StepSpeed(Step),
    ResetSpeed,
    ToggleMute,
    OpenSubtitle,
    ToggleSubtitles,
    CycleSubtitles,
    SelectSubtitle(SubtitleChoice),
    SelectAudio(AudioChoice),
    SetSpeed(PlaybackRate),
    ChangeVolume(Step),
    SetVolume(f64),
    ZoomIn,
    ZoomOut,
    ZoomFit,
    ZoomActual,
    ZoomToggle,
    Rotate(QuarterTurn),
    ResetRotation,
    ToggleMarkup,
    MarkupBox,
    MarkupArrow,
    CopyMarkup,
    ClearMarkup,
    Save,
    Trash,
    MarkupUndo,
    TrashUndo,
    ToggleFullscreen,
    ToggleHelp,
    CancelMarkupDraft,
    CancelMarkup,
    HideHelp,
    LeaveFullscreen,
    Close,
}

impl Action {
    pub(super) const CONFIGURABLE: &'static [(Action, &'static str)] = &[
        (Self::OpenFile, "Open a file"),
        (Self::OpenFolder, "Open a folder"),
        (Self::ShowInFiles, "Show the source file in Files"),
        (
            Self::OpenWith,
            "Open the source file with another application",
        ),
        (Self::Right, "Next image, or pan when zoomed in"),
        (Self::Left, "Previous image, or pan when zoomed in"),
        (Self::Up, "Volume up, or pan when zoomed in"),
        (Self::Down, "Volume down, or pan when zoomed in"),
        (Self::Next, "Next image"),
        (Self::Previous, "Previous image"),
        (Self::First, "First image"),
        (Self::Last, "Last image"),
        (
            Self::PlayPause,
            "Play / pause video or animation; next still image",
        ),
        (Self::SeekBack, "Seek back 10 seconds"),
        (Self::SeekForward, "Seek forward 10 seconds"),
        (Self::SpeedDown, "Slower video playback"),
        (Self::SpeedUp, "Faster video playback"),
        (Self::SpeedReset, "Reset video speed to 1x"),
        (Self::Mute, "Mute audio"),
        (Self::SubtitleOpen, "Add an external subtitle"),
        (Self::SubtitleToggle, "Show or hide subtitles"),
        (Self::SubtitleCycle, "Next subtitle track"),
        (Self::VolumeUp, "Volume up"),
        (Self::VolumeDown, "Volume down"),
        (Self::ZoomIn, "Zoom in"),
        (Self::ZoomOut, "Zoom out"),
        (Self::ZoomFit, "Fit to window"),
        (Self::ZoomActual, "Actual size, 100%"),
        (Self::ZoomToggle, "Toggle fit and 100%"),
        (Self::RotateClockwise, "Rotate right"),
        (Self::RotateCounterclockwise, "Rotate left"),
        (Self::Markup, "Start or cancel Quick Markup"),
        (Self::MarkupBox, "Quick Markup box tool"),
        (Self::MarkupArrow, "Quick Markup arrow tool"),
        (Self::MarkupCopy, "Copy the annotated image"),
        (Self::MarkupClear, "Clear all annotations"),
        (Self::Save, "Save rotation to the file"),
        (Self::Trash, "Move to trash"),
        (Self::Undo, "Undo delete or last annotation"),
        (Self::Fullscreen, "Fullscreen"),
        (Self::Help, "This list"),
        (Self::Close, "Quit"),
        (Self::Escape, ""),
    ];

    pub(super) const DEFAULT_BINDS: &'static [(&'static str, Action)] = &[
        ("<Control>o", Self::OpenFile),
        ("<Control><Shift>o", Self::OpenFolder),
        ("<Control><Alt>f", Self::ShowInFiles),
        ("<Control><Alt>o", Self::OpenWith),
        ("Right", Self::Right),
        ("Left", Self::Left),
        ("Up", Self::Up),
        ("Down", Self::Down),
        ("space", Self::PlayPause),
        ("Page_Down", Self::Next),
        ("BackSpace", Self::Previous),
        ("Page_Up", Self::Previous),
        ("Home", Self::First),
        ("End", Self::Last),
        ("plus", Self::ZoomIn),
        ("equal", Self::ZoomIn),
        ("KP_Add", Self::ZoomIn),
        ("minus", Self::ZoomOut),
        ("KP_Subtract", Self::ZoomOut),
        ("0", Self::ZoomFit),
        ("1", Self::ZoomActual),
        ("z", Self::ZoomToggle),
        ("r", Self::RotateClockwise),
        ("<Shift>r", Self::RotateCounterclockwise),
        ("a", Self::Markup),
        ("b", Self::MarkupBox),
        ("<Shift>a", Self::MarkupArrow),
        ("<Control>c", Self::MarkupCopy),
        ("c", Self::MarkupClear),
        ("s", Self::Save),
        ("j", Self::SeekBack),
        ("l", Self::SeekForward),
        ("<Shift>Left", Self::SeekBack),
        ("<Shift>Right", Self::SeekForward),
        ("bracketleft", Self::SpeedDown),
        ("bracketright", Self::SpeedUp),
        ("backslash", Self::SpeedReset),
        ("m", Self::Mute),
        ("v", Self::SubtitleToggle),
        ("<Shift>v", Self::SubtitleCycle),
        ("Delete", Self::Trash),
        ("KP_Delete", Self::Trash),
        ("<Control>z", Self::Undo),
        ("f", Self::Fullscreen),
        ("F11", Self::Fullscreen),
        ("q", Self::Close),
        ("question", Self::Help),
        ("Escape", Self::Escape),
    ];

    /// Stateful, menu-only GActions use the same vocabulary and policy but
    /// are not configurable keybinding names or help rows.
    pub(super) const PARAMETERIZED: &'static [Action] =
        &[Self::SubtitleSelect, Self::AudioSelect, Self::SpeedSet];

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::OpenFile => "open-file",
            Self::OpenFolder => "open-folder",
            Self::ShowInFiles => "show-in-files",
            Self::OpenWith => "open-with",
            Self::Right => "right",
            Self::Left => "left",
            Self::Up => "up",
            Self::Down => "down",
            Self::Next => "next",
            Self::Previous => "prev",
            Self::First => "first",
            Self::Last => "last",
            Self::PlayPause => "play-pause",
            Self::SeekBack => "seek-back",
            Self::SeekForward => "seek-forward",
            Self::SpeedDown => "speed-down",
            Self::SpeedUp => "speed-up",
            Self::SpeedReset => "speed-reset",
            Self::Mute => "mute",
            Self::SubtitleOpen => "subtitle-open",
            Self::SubtitleToggle => "subtitle-toggle",
            Self::SubtitleCycle => "subtitle-cycle",
            Self::VolumeUp => "volume-up",
            Self::VolumeDown => "volume-down",
            Self::ZoomIn => "zoom-in",
            Self::ZoomOut => "zoom-out",
            Self::ZoomFit => "zoom-fit",
            Self::ZoomActual => "zoom-actual",
            Self::ZoomToggle => "zoom-toggle",
            Self::RotateClockwise => "rotate-cw",
            Self::RotateCounterclockwise => "rotate-ccw",
            Self::Markup => "markup",
            Self::MarkupBox => "markup-box",
            Self::MarkupArrow => "markup-arrow",
            Self::MarkupCopy => "markup-copy",
            Self::MarkupClear => "markup-clear",
            Self::Save => "save",
            Self::Trash => "trash",
            Self::Undo => "undo",
            Self::Fullscreen => "fullscreen",
            Self::Help => "help",
            Self::Close => "close",
            Self::Escape => "escape",
            Self::SubtitleSelect => "subtitle",
            Self::AudioSelect => "audio",
            Self::SpeedSet => "speed",
        }
    }

    pub(super) fn detailed_name(self) -> String {
        format!("win.{}", self.name())
    }

    pub(super) fn parse(name: &str) -> Option<Self> {
        Self::CONFIGURABLE
            .iter()
            .find_map(|(action, _)| (action.name() == name).then_some(*action))
    }

    pub(super) fn all() -> impl Iterator<Item = Self> {
        Self::CONFIGURABLE
            .iter()
            .map(|(action, _)| *action)
            .chain(Self::PARAMETERIZED.iter().copied())
    }

    pub(super) fn resolve(self, state: WorkspaceState) -> Option<Command> {
        let media = state.media;
        let viewing = matches!(
            media,
            Media::Image { .. } | Media::AnimatedImage | Media::Video
        );
        let video = media == Media::Video;
        let image = matches!(media, Media::Image { .. } | Media::AnimatedImage);
        let normal = !state.marking;
        let command = match self {
            Self::OpenFile if normal => Command::OpenFile,
            Self::OpenFolder if normal => Command::OpenFolder,
            Self::ShowInFiles if normal && state.can_handoff => Command::ShowInFiles,
            Self::OpenWith if normal && state.can_handoff => Command::OpenWith,
            Self::Right if state.pannable => Command::Pan(PanDirection::Right),
            Self::Left if state.pannable => Command::Pan(PanDirection::Left),
            Self::Up if state.pannable => Command::Pan(PanDirection::Up),
            Self::Down if state.pannable => Command::Pan(PanDirection::Down),
            Self::Right if normal && state.has_navigation => Command::Next,
            Self::Left if normal && state.has_navigation => Command::Previous,
            Self::Up if normal && video => Command::ChangeVolume(Step::Forward),
            Self::Down if normal && video => Command::ChangeVolume(Step::Backward),
            Self::Next if normal && state.has_navigation => Command::Next,
            Self::Previous if normal && state.has_navigation => Command::Previous,
            Self::First if normal && state.has_navigation => Command::First,
            Self::Last if normal && state.has_navigation => Command::Last,
            Self::PlayPause if media == Media::AnimatedImage => Command::ToggleAnimation,
            Self::PlayPause if video => Command::TogglePlayback,
            Self::PlayPause if normal && state.has_navigation => Command::Next,
            Self::SeekBack if video && normal => Command::Seek(Step::Backward),
            Self::SeekForward if video && normal => Command::Seek(Step::Forward),
            Self::SpeedDown if video && normal => Command::StepSpeed(Step::Backward),
            Self::SpeedUp if video && normal => Command::StepSpeed(Step::Forward),
            Self::SpeedReset if video && normal => Command::ResetSpeed,
            Self::Mute if video && normal => Command::ToggleMute,
            Self::SubtitleOpen if video && normal => Command::OpenSubtitle,
            Self::SubtitleToggle if video && normal => Command::ToggleSubtitles,
            Self::SubtitleCycle if video && normal => Command::CycleSubtitles,
            Self::VolumeUp if video && normal => Command::ChangeVolume(Step::Forward),
            Self::VolumeDown if video && normal => Command::ChangeVolume(Step::Backward),
            Self::ZoomIn if viewing => Command::ZoomIn,
            Self::ZoomOut if viewing => Command::ZoomOut,
            Self::ZoomFit if viewing => Command::ZoomFit,
            Self::ZoomActual if viewing => Command::ZoomActual,
            Self::ZoomToggle if viewing => Command::ZoomToggle,
            Self::RotateClockwise if image => Command::Rotate(QuarterTurn::Clockwise),
            Self::RotateCounterclockwise if image => Command::Rotate(QuarterTurn::Counterclockwise),
            Self::Markup
                if matches!(
                    media,
                    Media::Image {
                        markup_available: true
                    }
                ) || state.marking =>
            {
                Command::ToggleMarkup
            }
            Self::MarkupBox if state.marking => Command::MarkupBox,
            Self::MarkupArrow if state.marking => Command::MarkupArrow,
            Self::MarkupCopy if state.markup_can_copy => Command::CopyMarkup,
            Self::MarkupClear if state.marking && state.markup_shapes => Command::ClearMarkup,
            Self::Save if image && state.can_save && normal => Command::Save,
            Self::Trash
                if !matches!(media, Media::Empty | Media::Loading) && state.can_trash && normal =>
            {
                Command::Trash
            }
            Self::Undo if state.markup_can_undo => Command::MarkupUndo,
            Self::Undo if normal && state.can_undo_trash => Command::TrashUndo,
            Self::Fullscreen => Command::ToggleFullscreen,
            Self::Help => Command::ToggleHelp,
            Self::Close => Command::Close,
            Self::Escape if state.markup_draft => Command::CancelMarkupDraft,
            Self::Escape if state.marking => Command::CancelMarkup,
            Self::Escape if state.help_visible => Command::HideHelp,
            Self::Escape if state.fullscreen => Command::LeaveFullscreen,
            Self::Escape => Command::Close,
            Self::OpenFile
            | Self::OpenFolder
            | Self::ShowInFiles
            | Self::OpenWith
            | Self::Right
            | Self::Left
            | Self::Up
            | Self::Down
            | Self::Next
            | Self::Previous
            | Self::First
            | Self::Last
            | Self::PlayPause
            | Self::SeekBack
            | Self::SeekForward
            | Self::SpeedDown
            | Self::SpeedUp
            | Self::SpeedReset
            | Self::Mute
            | Self::SubtitleOpen
            | Self::SubtitleToggle
            | Self::SubtitleCycle
            | Self::VolumeUp
            | Self::VolumeDown
            | Self::ZoomIn
            | Self::ZoomOut
            | Self::ZoomFit
            | Self::ZoomActual
            | Self::ZoomToggle
            | Self::RotateClockwise
            | Self::RotateCounterclockwise
            | Self::Markup
            | Self::MarkupBox
            | Self::MarkupArrow
            | Self::MarkupCopy
            | Self::MarkupClear
            | Self::Save
            | Self::Trash
            | Self::Undo
            | Self::SubtitleSelect
            | Self::AudioSelect
            | Self::SpeedSet => return None,
        };
        Some(command)
    }

    pub(super) fn resolve_subtitle(
        self,
        state: WorkspaceState,
        choice: SubtitleChoice,
    ) -> Option<Command> {
        (self == Self::SubtitleSelect && self.parameterized_available(state) == Some(true))
            .then_some(Command::SelectSubtitle(choice))
    }

    pub(super) fn resolve_audio(
        self,
        state: WorkspaceState,
        choice: AudioChoice,
    ) -> Option<Command> {
        (self == Self::AudioSelect && self.parameterized_available(state) == Some(true))
            .then_some(Command::SelectAudio(choice))
    }

    pub(super) fn resolve_speed(self, state: WorkspaceState, rate: f64) -> Option<Command> {
        (self == Self::SpeedSet && self.parameterized_available(state) == Some(true))
            .then(|| PlaybackRate::new(rate))
            .flatten()
            .map(Command::SetSpeed)
    }

    pub(super) fn enabled(self, state: WorkspaceState) -> bool {
        self.parameterized_available(state)
            .unwrap_or_else(|| self.resolve(state).is_some())
    }

    fn parameterized_available(self, state: WorkspaceState) -> Option<bool> {
        matches!(
            self,
            Self::SubtitleSelect | Self::AudioSelect | Self::SpeedSet
        )
        .then_some(state.media == Media::Video && !state.marking)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(media: Media) -> WorkspaceState {
        WorkspaceState {
            media,
            has_navigation: false,
            can_handoff: false,
            can_trash: true,
            pannable: false,
            marking: false,
            markup_draft: false,
            markup_shapes: false,
            markup_can_copy: false,
            markup_can_undo: false,
            can_save: false,
            can_undo_trash: false,
            help_visible: false,
            fullscreen: false,
        }
    }

    #[test]
    fn trash_is_unavailable_while_destination_is_loading() {
        assert_eq!(Action::Trash.resolve(state(Media::Loading)), None);
        assert_eq!(Action::Trash.resolve(state(Media::Empty)), None);
        assert_eq!(
            Action::Trash.resolve(state(Media::Error)),
            Some(Command::Trash)
        );
    }

    #[test]
    fn handoff_requires_a_target_and_idle_request_outside_markup() {
        for media in [
            Media::Empty,
            Media::Loading,
            Media::Image {
                markup_available: true,
            },
            Media::AnimatedImage,
            Media::Video,
            Media::Error,
        ] {
            let mut current = state(media);
            for (action, command) in [
                (Action::ShowInFiles, Command::ShowInFiles),
                (Action::OpenWith, Command::OpenWith),
            ] {
                assert!(!action.enabled(current));
                current.can_handoff = true;
                assert_eq!(action.resolve(current), Some(command));
                assert!(action.enabled(current));
                current.marking = true;
                assert!(!action.enabled(current));
                assert_eq!(action.resolve(current), None);
                current.marking = false;
                assert!(action.enabled(current));
                current.can_handoff = false;
                assert_eq!(action.resolve(current), None);
            }
        }
    }

    #[test]
    fn play_pause_selects_animation_video_or_still_navigation() {
        let animation = state(Media::AnimatedImage);
        assert_eq!(
            Action::PlayPause.resolve(animation),
            Some(Command::ToggleAnimation)
        );
        assert_eq!(Action::SeekForward.resolve(animation), None);
        assert_eq!(Action::Markup.resolve(animation), None);
        assert_eq!(
            Action::RotateClockwise.resolve(animation),
            Some(Command::Rotate(QuarterTurn::Clockwise))
        );
        let mut still = state(Media::Image {
            markup_available: true,
        });
        still.has_navigation = true;
        assert_eq!(Action::PlayPause.resolve(still), Some(Command::Next));
        assert_eq!(
            Action::PlayPause.resolve(state(Media::Video)),
            Some(Command::TogglePlayback)
        );
    }

    #[test]
    fn contextual_commands_resolve_from_workspace_state() {
        let mut image = state(Media::Image {
            markup_available: true,
        });
        image.has_navigation = true;
        assert_eq!(Action::Right.resolve(image), Some(Command::Next));
        image.pannable = true;
        assert_eq!(
            Action::Right.resolve(image),
            Some(Command::Pan(PanDirection::Right))
        );
        image.marking = true;
        image.pannable = false;
        assert_eq!(Action::Right.resolve(image), None);

        let video = state(Media::Video);
        assert_eq!(
            Action::PlayPause.resolve(video),
            Some(Command::TogglePlayback)
        );
        assert_eq!(
            Action::Up.resolve(video),
            Some(Command::ChangeVolume(Step::Forward))
        );
    }

    #[test]
    fn escape_and_undo_follow_explicit_context_precedence() {
        let mut current = state(Media::Image {
            markup_available: true,
        });
        current.marking = true;
        current.markup_draft = true;
        current.markup_can_undo = true;
        current.can_undo_trash = true;
        assert_eq!(
            Action::Escape.resolve(current),
            Some(Command::CancelMarkupDraft)
        );
        assert_eq!(Action::Undo.resolve(current), Some(Command::MarkupUndo));
        current.markup_draft = false;
        assert_eq!(Action::Escape.resolve(current), Some(Command::CancelMarkup));
    }

    #[test]
    fn unavailable_commands_are_disabled_by_the_same_policy() {
        let empty = state(Media::Empty);
        assert_eq!(Action::Trash.resolve(empty), None);
        assert_eq!(Action::ZoomIn.resolve(empty), None);
        assert!(Action::OpenFile.resolve(empty).is_some());
        assert!(Action::Escape.resolve(empty).is_some());
    }

    #[test]
    fn parameterized_video_actions_share_context_policy() {
        let video = state(Media::Video);
        assert_eq!(
            Action::SubtitleSelect.resolve_subtitle(video, SubtitleChoice::Off),
            Some(Command::SelectSubtitle(SubtitleChoice::Off))
        );
        assert_eq!(
            Action::AudioSelect.resolve_audio(video, AudioChoice::Automatic),
            Some(Command::SelectAudio(AudioChoice::Automatic))
        );
        assert_eq!(
            Action::SpeedSet.resolve_speed(video, 1.25),
            Some(Command::SetSpeed(PlaybackRate::new(1.25).unwrap()))
        );
        assert_eq!(
            Action::AudioSelect.resolve_subtitle(video, SubtitleChoice::Off),
            None
        );
        assert_eq!(Action::SpeedSet.resolve_speed(video, 3.0), None);
        assert!(!Action::SpeedSet.enabled(state(Media::Empty)));
    }

    #[test]
    fn registered_action_names_are_unique_and_config_boundary_stays_compatible() {
        let mut names = std::collections::BTreeSet::new();
        for action in Action::all() {
            assert!(names.insert(action.name()), "duplicate action name");
        }
        for action in Action::PARAMETERIZED {
            assert_eq!(Action::parse(action.name()), None);
        }
    }

    #[test]
    fn rotation_remains_available_during_markup() {
        let mut image = state(Media::Image {
            markup_available: true,
        });
        image.marking = true;
        assert_eq!(
            Action::RotateClockwise.resolve(image),
            Some(Command::Rotate(QuarterTurn::Clockwise))
        );
    }
}
