//! Bind the caller's selection before the child runs. A saved instance
//! includes all effective parameters, including those inherited from defaults.
use crate::{Design, Error, Result, design::Selection, error::protocol};
use serde_json::Value;

pub(super) enum Target<'a> {
    Named {
        top: &'a str,
        parameters: &'a [(String, String)],
    },
    Saved {
        design: &'a Design,
        instance: Value,
    },
}

impl<'a> Target<'a> {
    pub fn bind(design: &'a Design) -> Result<Self> {
        match &design.selection {
            Selection::Top(top) => Ok(Self::Named {
                top,
                parameters: &design.parameters,
            }),
            Selection::Instance(path) => {
                let bytes = std::fs::read(design.absolute(path)?)?;
                let mut instance = crate::json::parse(&bytes)
                    .map_err(|e| Error::Invalid(format!("invalid saved instance: {e}")))?;
                if instance["schema_version"] != 1
                    || instance["mode"] != "concrete"
                    || !instance["top"].is_string()
                    || !instance["module"].is_string()
                {
                    return Err(Error::Invalid("expected a concrete v1 instance".into()));
                }
                let parameters = instance["parameters"]
                    .as_object_mut()
                    .ok_or_else(|| Error::Invalid("missing instance parameters".into()))?;
                for value in parameters.values_mut() {
                    // The instance schema stores natural numbers in decimal strings.
                    if let Some(s) = value.as_str() {
                        *value = s
                            .parse::<u64>()
                            .map_err(|_| Error::Invalid("invalid saved parameter".into()))?
                            .into();
                    } else if !value.is_boolean() {
                        return Err(Error::Invalid("invalid saved parameter".into()));
                    }
                }
                Ok(Self::Saved { design, instance })
            }
        }
    }

    pub fn check(self, report: &Value, plan: bool) -> Result<()> {
        match self {
            Self::Saved { design, instance } => {
                if instance["top"] != report["top"] && !relocated(design, &report["top"])? {
                    return Err(protocol("formal target differs from saved instance"));
                }
                if plan
                    && (instance["module"] != report["module"]
                        || instance["parameters"] != report["parameters"])
                {
                    return Err(protocol(
                        "formal module or parameters differ from saved instance",
                    ));
                }
            }
            Self::Named { top, parameters } => {
                if report["top"] != top {
                    return Err(protocol("formal target changed"));
                }
                if plan {
                    for (name, value) in parameters {
                        let expected = match value.as_str() {
                            "true" => Value::Bool(true),
                            "false" => Value::Bool(false),
                            n => Value::from(n.parse::<u64>().map_err(protocol)?),
                        };
                        if report["parameters"][name] != expected {
                            return Err(protocol(format!("formal parameter {name} changed")));
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

// Only the compiler can determine whether an instance can be relocated.
// Re-resolve the user's original selection without trusting a reported path.
fn relocated(design: &Design, top: &Value) -> Result<bool> {
    let out = design.command("inspect")?.arg("--json").output()?;
    if !out.status.success() {
        return Ok(false);
    }
    let resolved = crate::json::parse(&out.stdout).map_err(protocol)?;
    Ok(resolved["schema_version"] == 1
        && resolved["top"] == *top
        && resolved["hierarchy"][0]["canonical_path"] == *top)
}
