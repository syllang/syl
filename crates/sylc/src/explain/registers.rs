//! Complete versioned maps, validated by the actual CSR parser on both sides.
use super::{Example, Explanation, catalog::source};

const fn map(before: &'static str, after: &'static str) -> Example {
    Example {
        file: "control.toml",
        args: &["csr", "control.toml", "--check"],
        ..source(before, after)
    }
}

macro_rules! control {
    ($version:literal, $width:literal, $offset:literal) => {
        control!(
            $version,
            $width,
            $offset,
            r#"{name="enable", lsb=0, width=1, access="rw", reset=0}"#
        )
    };
    ($version:literal, $width:literal, $offset:literal, $fields:literal) => {
        concat!(
            "schema_version = ",
            $version,
            "\n",
            "name = \"Control\"\naddress_width = 8\ndata_width = ",
            $width,
            "\n",
            "[[registers]]\nname = \"config\"\noffset = ",
            $offset,
            "\n",
            "fields = [",
            $fields,
            "]\n"
        )
    };
}

const CONTROL: &str = control!(1, 32, 4);
const STATUS: &str = control!(
    1,
    32,
    4,
    r#"
    {name="enable", lsb=0, width=1, access="rw", reset=0},
    {name="fault", lsb=1, width=1, access="ro"},
"#
);

macro_rules! irq {
    ($field:literal) => {
        concat!(
            "schema_version=1\nname=\"Interrupt\"\naddress_width=8\ndata_width=32\n",
            "[[registers]]\nname=\"irq\"\noffset=0\n",
            "fields=[{name=\"ctrl_enable\", lsb=0, width=1, access=\"ro\"}]\n",
            "[[registers]]\nname=\"irq_ctrl\"\noffset=4\n",
            "fields=[{name=\"",
            $field,
            "\", lsb=0, width=1, access=\"ro\"}]\n"
        )
    };
}

pub(super) static ENTRIES: &[Explanation] = &[
    Explanation {
        code: "E_CSR_ALIGNMENT",
        summary: "A register byte offset is not aligned to the bus word size.",
        suggestion: "Use a byte offset divisible by data_width / 8. A 32-bit register needs a multiple of four. Check the neighboring address ranges and regenerate all consumers.",
        example: map(control!(1, 32, 2), CONTROL),
    },
    Explanation {
        code: "E_CSR_OVERLAP",
        summary: "Two register byte ranges or two fields in one word overlap.",
        suggestion: "Compare the primary and related locations. Reserve a full word per offset and allocate disjoint bit ranges within each register. Regenerate the hardware and software definitions together.",
        example: map(
            control!(
                1,
                32,
                4,
                r#"
    {name="enable", lsb=0, width=1, access="rw", reset=0},
    {name="fault", lsb=0, width=1, access="ro"},
"#
            ),
            STATUS,
        ),
    },
    Explanation {
        code: "E_CSR_RANGE",
        summary: "A register or field extends beyond the declared address or data width.",
        suggestion: "Count addresses in bytes and bits from zero. For an 8-bit byte address space the last aligned 32-bit word starts at 252. A field must satisfy lsb + width <= data_width.",
        example: map(control!(1, 32, 256), control!(1, 32, 252)),
    },
    Explanation {
        code: "E_CSR_WIDTH",
        summary: "The bus or field width is outside the supported range.",
        suggestion: "Choose 8, 16, 32 or 64 data bits and 1 to 32 address bits, with room for a whole register. Give each field a positive width within the word.",
        example: map(control!(1, 24, 4), CONTROL),
    },
    Explanation {
        code: "E_CSR_RESET",
        summary: "A field's reset setting is missing, unexpected or out of range.",
        suggestion: "Provide an in-range integer reset for stored rw and w1c fields. Set signed = true for signed integers. Quoted hex values specify the raw bits. Omit reset for live ro inputs and pulse outputs.",
        example: map(
            control!(1, 32, 4, r#"{name="enable", lsb=0, width=1, access="rw"}"#),
            CONTROL,
        ),
    },
    Explanation {
        code: "E_CSR_ACCESS",
        summary: "The field declares an unsupported access mode.",
        suggestion: "Use ro for a live input, rw for stored data, w1c for write-one-to-clear bits, or pulse for a one-cycle output. Here enable is stored and readable.",
        example: map(
            control!(
                1,
                32,
                4,
                r#"{name="enable", lsb=0, width=1, access="wr", reset=0}"#
            ),
            CONTROL,
        ),
    },
    Explanation {
        code: "E_CSR_SCHEMA",
        summary: "The TOML input does not match the register map schema.",
        suggestion: "Check the reported key and value type against the starter map in csr --help. The position of a field is named lsb.",
        example: map(
            control!(
                1,
                32,
                4,
                r#"{name="enable", bit=0, width=1, access="rw", reset=0}"#
            ),
            CONTROL,
        ),
    },
    Explanation {
        code: "E_CSR_VERSION",
        summary: "The declared register map schema version is unsupported.",
        suggestion: "Check the whole map against version 1 before changing the version marker. Use csr --help for a complete version 1 example.",
        example: map(control!(2, 32, 4), CONTROL),
    },
    Explanation {
        code: "E_CSR_EMPTY",
        summary: "A register map has no registers or a register has no fields.",
        suggestion: "Provide a register with at least one field. Define the bit positions and access behavior explicitly.",
        example: map(control!(1, 32, 4, ""), CONTROL),
    },
    Explanation {
        code: "E_CSR_NAME",
        summary: "An identifier cannot be used safely by every generated target.",
        suggestion: "Start the cell name with an uppercase ASCII letter. Use short portable names starting with a letter, avoid reserved words, and place single underscores only between letters or digits.",
        example: map(
            control!(
                1,
                32,
                4,
                r#"{name="bad-name", lsb=0, width=1, access="rw", reset=0}"#
            ),
            CONTROL,
        ),
    },
    Explanation {
        code: "E_CSR_NAME_COLLISION",
        summary: "Two register and field pairs generate the same flattened symbol.",
        suggestion: "Compare both locations and join the register and field names with an underscore. Here irq.ctrl_enable and irq_ctrl.enable both become IRQ_CTRL_ENABLE. Choose a unique name before regenerating consumers.",
        example: map(irq!("enable"), irq!("mask")),
    },
    Explanation {
        code: "E_CSR_DESCRIPTION",
        summary: "A description contains a disallowed control or bidirectional formatting character.",
        suggestion: "Check the text and its TOML escapes. Remove the reported character and keep the description in plain text.",
        example: map(
            control!(
                1,
                32,
                4,
                r#"{name="enable", lsb=0, width=1, access="rw", reset=0, description="Enable\u001B"}"#
            ),
            control!(
                1,
                32,
                4,
                r#"{name="enable", lsb=0, width=1, access="rw", reset=0, description="Enable"}"#
            ),
        ),
    },
    Explanation {
        code: "E_CSR_DUPLICATE",
        summary: "Two register or field names coincide when case is ignored.",
        suggestion: "Choose distinct register names across the map and distinct field names within each register. A case-only rename can still collide in generated software.",
        example: map(
            control!(
                1,
                32,
                4,
                r#"
    {name="enable", lsb=0, width=1, access="rw", reset=0},
    {name="Enable", lsb=1, width=1, access="ro"},
"#
            ),
            STATUS,
        ),
    },
];
