use syl_hw::HwOrigin;

/// One named generate scope, optionally specialized to a loop iteration.
#[derive(Clone, Debug)]
pub struct Generate {
    pub label: String,
    pub iteration: Option<(String, u64)>,
}

/// Syl identity of a concrete signal or instance after expansion.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SourceName {
    pub path: String,
    pub name: String,
    /// Source-level instance paths, one per inline expansion, outermost first.
    pub expansions: Vec<String>,
}

impl SourceName {
    /// Resolve a physical net or instance through its inline origin and generates.
    pub fn from_physical(
        parent: &str,
        generates: &[Generate],
        physical: &str,
        origin: &HwOrigin,
    ) -> Self {
        let local = origin
            .expansion_stack()
            .last()
            .and_then(|frame| physical.strip_prefix(frame.instance()))
            .and_then(|suffix| suffix.strip_prefix('_'))
            .unwrap_or(physical);
        let field = origin.source_field().unwrap_or(local);
        // A pre-expanded generate can add a unique prefix outside the in-place
        // stack. Keep that prefix in the path while exposing the Syl field.
        let leaf = if local.ends_with(field) && local != field {
            local
        } else {
            field
        };
        Self::location(parent, generates, leaf, field, origin)
    }

    /// Resolve an explicit source binding, including indexed instance names.
    pub fn from_binding(
        parent: &str,
        generates: &[Generate],
        binding: &str,
        origin: &HwOrigin,
    ) -> Self {
        Self::location(parent, generates, binding, binding, origin)
    }

    fn location(
        parent: &str,
        generates: &[Generate],
        leaf: &str,
        field: &str,
        origin: &HwOrigin,
    ) -> Self {
        let mut relative = String::new();
        let mut expansions = Vec::new();
        let mut prefix = String::new();
        for frame in origin.expansion_stack() {
            let instance = frame.instance();
            relative.push('.');
            relative.push_str(
                frame
                    .source_name()
                    .unwrap_or_else(|| instance.strip_prefix(&prefix).unwrap_or(instance)),
            );
            prefix = format!("{instance}_");
            expansions.push(relative.clone());
        }
        if !leaf.is_empty() {
            relative.push('.');
            relative.push_str(leaf);
        }
        let mut field = field.to_owned();
        let mut path = parent.to_owned();
        for generate in generates {
            if let Some((index, value)) = &generate.iteration {
                let symbolic = format!("[{index}]");
                if relative.contains(&symbolic) {
                    // A bound array element already names this iteration. Keep
                    // any enclosing anonymous generate scopes for uniqueness.
                    let concrete = format!("[{value}]");
                    relative = relative.replace(&symbolic, &concrete);
                    field = field.replace(&symbolic, &concrete);
                    for expansion in &mut expansions {
                        *expansion = expansion.replace(&symbolic, &concrete);
                    }
                    continue;
                }
            }
            path.push('.');
            path.push_str(&generate.label);
        }
        for expansion in &mut expansions {
            expansion.insert_str(0, &path);
        }
        path.push_str(&relative);
        Self {
            expansions,
            path,
            name: field,
        }
    }
}
