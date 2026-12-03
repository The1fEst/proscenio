#[derive(Clone, Copy, PartialEq)]
pub enum Shape {
    Normal,
    Fn,
    Tab,
    Shift,
    Control,
    Space,
    Expand,
    Empty,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Normal,
    Modkey,
    Spacer,
}

pub struct Key {
    pub kind: Kind,
    pub label: &'static str,
    pub shift: Option<&'static str>,
    pub caps: Option<&'static str>,
    pub shape: Shape,
    pub code: u16,
    pub is_character: bool,
}

const fn key(label: &'static str, shape: Shape, code: u16) -> Key {
    Key {
        kind: Kind::Normal,
        label,
        shift: None,
        caps: None,
        shape,
        code,
        is_character: false,
    }
}

const fn character(code: u16) -> Key {
    shaped_character(Shape::Normal, code)
}

const fn shaped_character(shape: Shape, code: u16) -> Key {
    Key {
        kind: Kind::Normal,
        label: "",
        shift: None,
        caps: None,
        shape,
        code,
        is_character: true,
    }
}

const fn modkey(label: &'static str, shape: Shape, code: u16) -> Key {
    Key {
        kind: Kind::Modkey,
        label,
        shift: None,
        caps: None,
        shape,
        code,
        is_character: false,
    }
}

const fn shift_key(
    label: &'static str,
    shift: &'static str,
    caps: &'static str,
    shape: Shape,
    code: u16,
) -> Key {
    Key {
        kind: Kind::Modkey,
        label,
        shift: Some(shift),
        caps: Some(caps),
        shape,
        code,
        is_character: false,
    }
}

const SPACER: Key = Key {
    kind: Kind::Spacer,
    label: "",
    shift: None,
    caps: None,
    shape: Shape::Empty,
    code: 0,
    is_character: false,
};

const fn function(label: &'static str, code: u16) -> Key {
    key(label, Shape::Fn, code)
}

pub const ROWS: &[&[Key]] = &[
    &[
        function("Esc", 1),
        function("F1", 59),
        function("F2", 60),
        function("F3", 61),
        function("F4", 62),
        function("F5", 63),
        function("F6", 64),
        function("F7", 65),
        function("F8", 66),
        function("F9", 67),
        function("F10", 68),
        function("F11", 87),
        function("F12", 88),
        function("PrtSc", 99),
        function("Del", 111),
    ],
    &[
        character(41),
        character(2),
        character(3),
        character(4),
        character(5),
        character(6),
        character(7),
        character(8),
        character(9),
        character(10),
        character(11),
        character(12),
        character(13),
        key("Backspace", Shape::Expand, 14),
    ],
    &[
        key("Tab", Shape::Tab, 15),
        character(16),
        character(17),
        character(18),
        character(19),
        character(20),
        character(21),
        character(22),
        character(23),
        character(24),
        character(25),
        character(26),
        character(27),
        shaped_character(Shape::Expand, 43),
    ],
    &[
        SPACER,
        SPACER,
        character(30),
        character(31),
        character(32),
        character(33),
        character(34),
        character(35),
        character(36),
        character(37),
        character(38),
        character(39),
        character(40),
        key("Enter", Shape::Expand, 28),
    ],
    &[
        shift_key("Shift", "Shift", "Caps", Shape::Shift, 42),
        character(44),
        character(45),
        character(46),
        character(47),
        character(48),
        character(49),
        character(50),
        character(51),
        character(52),
        character(53),
        shift_key("Shift", "Shift", "Caps", Shape::Expand, 54),
    ],
    &[
        modkey("Ctrl", Shape::Control, 29),
        modkey("Alt", Shape::Normal, 56),
        key("Space", Shape::Space, 57),
        modkey("Alt", Shape::Normal, 100),
        key("Menu", Shape::Normal, 139),
        modkey("Ctrl", Shape::Control, 97),
    ],
];
