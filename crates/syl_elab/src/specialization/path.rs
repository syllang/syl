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

/// Give returned fields their caller-visible paths when a child also declares
/// a local of the same name. Only the colliding local gains a reserved
/// `$local` scope, e.g. `Top.stage.$local.valid`. Supply all specialized signals
/// and memories as (full path, source name, declaration byte offset) triples.
/// Statically folded branches can also shadow a name in the parent scope.
/// Each shadow gets its own path in declaration order. Repeated origins in
/// the same scope remain errors. Names and bindings remain unchanged.
pub fn qualify_local_paths<'a>(
    objects: impl IntoIterator<Item = (&'a mut String, &'a str, Option<usize>)>,
) -> Result<(), String> {
    let mut objects: Vec<_> = objects.into_iter().collect();
    objects.sort_unstable_by(|a, b| {
        a.0.as_str()
            .cmp(b.0.as_str())
            .then_with(|| b.1.len().cmp(&a.1.len()))
            .then_with(|| a.2.cmp(&b.2))
    });
    let mut changed = false;
    for group in objects.chunk_by_mut(|a, b| a.0 == b.0) {
        let [(public, outer, first), locals @ ..] = group else {
            continue;
        };
        // The longest source name belongs to the outermost caller. A nested
        // field can itself shadow a local in a deeper expansion.
        let mut previous = (*outer, *first);
        let mut ordinal = 0;
        for (path, name, offset) in locals {
            let nested = previous
                .0
                .strip_suffix(*name)
                .is_some_and(|p| p.ends_with('.'));
            let shadow = previous.0 == *name && previous.1.is_some() && previous.1 < *offset;
            if name.is_empty() || !public.ends_with(*outer) || !(nested || shadow) {
                return Err(format!("duplicate source path `{public}`"));
            }
            let boundary = path.len() - name.len();
            if ordinal == 0 || nested {
                path.insert_str(boundary, "$local.");
                ordinal = 1;
            } else {
                path.insert_str(boundary, &format!("$local[{ordinal}]."));
                ordinal += 1;
            }
            previous = (*name, *offset);
            changed = true;
        }
    }
    if changed {
        // Also reject malformed HWIR that already used the reserved component.
        objects.sort_unstable_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
        if let Some(pair) = objects.windows(2).find(|p| p[0].0 == p[1].0) {
            return Err(format!("duplicate source path `{}`", pair[0].0));
        }
    }
    Ok(())
}
