//! Fix the root's parameters after structural lowering. A recursive invocation
//! can have different arguments and must still refer to a generic definition.
use crate::{
    CompileError,
    sv_ir::{SvDesign, SvItem, SvParamDefault},
};
use std::collections::{BTreeMap, BTreeSet};
use syl_hw::{ParamValue, ParametricHwDesign, ParametricHwModule};

/// Name of the Yosys module attribute recording an evaluated top localparam.
/// Yosys omits localparams from its parameter_default_values JSON table.
pub fn bound_parameter_attribute(name: &str) -> String {
    format!("syl$bound${name}")
}

pub(super) fn bind(
    design: &mut SvDesign,
    hardware: &ParametricHwDesign,
    top: &ParametricHwModule,
    parameters: &BTreeMap<String, ParamValue>,
) -> Result<(), CompileError> {
    let module = design.modules.last().expect("selected top is emitted");
    let mut remaining = parameters.keys().collect::<BTreeSet<_>>();
    for (param, declaration) in module.params.iter().zip(top.params()) {
        let name = &param.name;
        let invalid = |reason| {
            CompileError::unsupported_hwir(format!("{reason} parameter {}.{name}", top.name()))
        };
        remaining.remove(name);
        let value = parameters.get(name).ok_or_else(|| invalid("missing"))?;
        if matches!(param.default, SvParamDefault::String(_))
            || matches!(value, ParamValue::Bool(_)) != declaration.is_bool()
        {
            return Err(invalid("wrong type for"));
        }
    }
    if let Some(name) = remaining.first() {
        return Err(CompileError::unsupported_hwir(format!(
            "unknown parameter {}.{name}",
            top.name()
        )));
    }
    if parameters.is_empty() {
        return Ok(());
    }

    let names: BTreeSet<_> = hardware.modules().iter().map(|m| m.name()).collect();
    let mut private = format!("{}__syl_template", top.name());
    while names.contains(private.as_str()) {
        private.push('_');
    }
    let mut recursive = false;
    for module in &mut design.modules {
        redirect(&mut module.items, top.name(), &private, &mut recursive);
    }
    let mut root = design.modules.pop().expect("selected top is emitted");
    if recursive {
        let mut template = root.clone();
        template.name = private;
        template.template_of = Some(top.name().into());
        design.modules.push(template);
    }
    for param in &mut root.params {
        param.default = SvParamDefault::Bound(parameters[&param.name]);
    }
    design.modules.push(root);
    Ok(())
}

fn redirect(items: &mut [SvItem], root: &str, private: &str, recursive: &mut bool) {
    for item in items {
        match item {
            SvItem::Instance(instance) if instance.module == root => {
                instance.module = private.into();
                *recursive = true;
            }
            SvItem::GenerateIf {
                then_items,
                else_items,
                ..
            } => {
                redirect(then_items, root, private, recursive);
                redirect(else_items, root, private, recursive);
            }
            SvItem::GenerateFor { items, .. } => redirect(items, root, private, recursive),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
