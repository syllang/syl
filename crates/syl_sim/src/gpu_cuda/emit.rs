//! Word expressions address a bit range in the packed SoA signal arena.
//! Lane-local signals are resolved through the selected family's slot map.
use crate::{
    HwBinaryOp as Op, HwResetPolarity, HwUnaryOp, Selector, SignalId, SimDesign, SimExpr as E,
    SimTarget,
};
use std::fmt::Write;

/// Concrete arena indices owned by a single partition (or the entire DUT).
pub(super) struct Resources {
    pub slots: Vec<usize>,
    pub regs: Vec<usize>,
    pub memories: Vec<usize>,
    pub assertions: Vec<usize>,
}

impl Resources {
    pub fn select(d: &SimDesign, owns: impl Fn(crate::InstanceId) -> bool) -> Self {
        Self {
            slots: d
                .signals
                .iter()
                .enumerate()
                .filter_map(|(i, s)| owns(s.source.instance).then_some(i))
                .collect(),
            regs: d
                .regs
                .iter()
                .enumerate()
                .filter_map(|(i, r)| owns(r.source.instance).then_some(i))
                .collect(),
            memories: d
                .memories
                .iter()
                .enumerate()
                .filter_map(|(i, m)| owns(m.source.instance).then_some(i))
                .collect(),
            assertions: d
                .assertions
                .iter()
                .enumerate()
                .filter_map(|(i, a)| owns(a.source.instance).then_some(i))
                .collect(),
        }
    }
}

pub(super) struct Emit<'a> {
    pub design: &'a SimDesign,
    pub bases: &'a [usize],
    pub local: Option<&'a Resources>,
    pub lane: usize,
    pub lanes: usize,
}

impl Emit<'_> {
    pub fn slot(&self, id: SignalId) -> Result<String, String> {
        if let Some(resources) = self.local
            && self.design.signal(id).source.instance.0 != 0
        {
            let index = resources
                .slots
                .iter()
                .position(|s| *s == id.0)
                .ok_or("cross-family dependency")?;
            return Ok(format!("family_slot_map[lane][{index}]"));
        }
        Ok(self.bases[id.0].to_string())
    }
    fn target(&self, t: &SimTarget) -> Result<(String, String, u32), String> {
        let mut low = 0;
        let mut width = self.design.signal(t.signal).width;
        for sel in &t.selectors {
            let Selector::Slice { low: l, high } = *sel else {
                return Err("dynamic signal selectors are unsupported".into());
            };
            if high >= width || high < l {
                return Err("invalid static slice".into());
            }
            low += l;
            width = high - l + 1;
        }
        if width > 128 {
            return Err(format!("wide unsliced expression on {:?}", t.signal));
        }
        let offset = if self.local.is_some()
            && self.design.signal(t.signal).source.instance.0 == 0
            && !t.selectors.is_empty()
        {
            if low as usize != self.lane * width as usize
                || self.design.signal(t.signal).width as usize != self.lanes * width as usize
            {
                return Err("non-uniform family port slice".into());
            }
            format!("(lane*{width})")
        } else {
            low.to_string()
        };
        Ok((self.slot(t.signal)?, offset, width))
    }
    fn width(&self, e: &E) -> Result<u32, String> {
        Ok(match e {
            E::PartSelect { width, .. } | E::Resize { width, .. } => *width,
            E::Read(t) => self.target(t)?.2,
            E::Int(n) => (65 - n.leading_zeros()).max(32),
            E::Zero | E::Bool(_) => 1,
            E::Concat(parts) => parts
                .iter()
                .try_fold(0, |w, p| self.width(p).map(|v| v + w))?,
            E::Project { selector, .. } => selector.width(),
            E::MemoryRead { memory, .. } => self.design.memories[memory.0].width,
            E::Unary { expr, .. } => self.width(expr)?,
            E::Binary { op, left, right } => match op {
                Op::Lt
                | Op::Gt
                | Op::Eq
                | Op::NotEq
                | Op::GtEq
                | Op::LtEq
                | Op::AndAnd
                | Op::OrOr => 1,
                Op::Shl | Op::Shr | Op::AShr => self.width(left)?,
                _ => self.width(left)?.max(self.width(right)?),
            },
            E::Mux {
                then_value,
                else_value,
                ..
            } => self.width(then_value)?.max(self.width(else_value)?),
            E::Select { arms, default, .. } => {
                arms.iter().try_fold(self.width(default)?, |w, (_, v)| {
                    self.width(v).map(|n| w.max(n))
                })?
            }
            E::HighZ => return Err("four-state logic is unsupported".into()),
        })
    }
    fn expr(&self, e: &E, context: u32) -> Result<String, String> {
        let width = match e {
            E::Unary {
                op: HwUnaryOp::BitNot,
                expr,
            } if !matches!(expr.as_ref(), E::Zero | E::HighZ) => self.width(expr)?,
            _ => self.width(e)?.max(context),
        };
        if width > 128 {
            return Err("expression exceeds 128 bits".into());
        }
        let v = match e {
            E::Read(t) => {
                if self.local.is_some()
                    && self.design.signal(t.signal).source.instance.0 == 0
                    && !self
                        .design
                        .top_ports()
                        .iter()
                        .any(|p| p.signal == t.signal && p.direction == crate::HwDirection::In)
                {
                    return Err("family input must read a top input or its own local state".into());
                }
                let (s, l, w) = self.target(t)?;
                let read = if w > 64 { "read_wide" } else { "read" };
                let value = format!("f.{read}({s},{l},{w})");
                return Ok(if width > 64 {
                    format!("Wide({value})")
                } else {
                    value
                });
            }
            E::Resize { expr, width: w } => {
                let v = self.expr(expr, *w)?;
                let bits = format!("(({v}) & wide_mask({w}))");
                if crate::runtime::signed(expr) {
                    format!("Wide(signed_bits({bits},{w}))")
                } else {
                    bits
                }
            }
            E::Unary {
                op: HwUnaryOp::Neg,
                expr,
            } => format!("(0ull-({}))", self.expr(expr, width)?),
            E::Unary {
                op: HwUnaryOp::BitNot,
                expr,
            } => format!("~({})", self.expr(expr, width)?),
            E::Unary {
                op: HwUnaryOp::Signed,
                expr,
            } => format!(
                "Wide(signed_bits({},{}))",
                self.expr(expr, 0)?,
                self.width(expr)?
            ),
            E::Unary {
                op: HwUnaryOp::Unsigned,
                expr,
            } => self.expr(expr, 0)?,
            E::Bool(b) => u8::from(*b).to_string(),
            E::Zero => "0ull".into(),
            E::Int(n) => format!("{n}ull"),
            E::Unary {
                op: HwUnaryOp::Not,
                expr,
            } => format!("!({})", self.expr(expr, 0)?),
            E::Binary { op, left, right } => {
                let symbol = match op {
                    Op::BitAnd => "&",
                    Op::BitOr => "|",
                    Op::BitXor => "^",
                    Op::AShr => ">>",
                    _ => <&'static str>::from(*op),
                };
                let operand_width = match op {
                    Op::AndAnd | Op::OrOr => 0,
                    Op::Eq | Op::NotEq | Op::Lt | Op::Gt | Op::LtEq | Op::GtEq => {
                        self.width(left)?.max(self.width(right)?)
                    }
                    _ => width,
                };
                let shift = matches!(op, Op::Shl | Op::Shr | Op::AShr);
                let mut a = self.expr(left, operand_width)?;
                let mut b = self.expr(right, if shift { 0 } else { operand_width })?;
                if shift {
                    a = if *op == Op::AShr {
                        format!("signed_bits({a},{width})")
                    } else {
                        format!("Wide({a})")
                    };
                    let large = if *op == Op::AShr {
                        format!("(({a}) >> 127)")
                    } else {
                        "0".into()
                    };
                    format!("(({b})>=128 ? {large} : (({a}) {symbol} ({b})))")
                } else {
                    let signed = crate::runtime::signed(left) && crate::runtime::signed(right);
                    if signed
                        && matches!(
                            op,
                            Op::Div | Op::Rem | Op::Lt | Op::Gt | Op::LtEq | Op::GtEq
                        )
                    {
                        a = format!("signed_bits({a},{operand_width})");
                        b = format!("signed_bits({b},{operand_width})");
                    }
                    if matches!(op, Op::Div | Op::Rem) {
                        format!("(({b})==0 ? 0 : (({a}) {symbol} ({b})))")
                    } else {
                        format!("(({a}) {symbol} ({b}))")
                    }
                }
            }
            E::Mux {
                cond,
                then_value,
                else_value,
            } => format!(
                "({} ? {} : {})",
                self.expr(cond, 0)?,
                self.expr(then_value, width)?,
                self.expr(else_value, width)?
            ),
            E::Select { arms, default, .. } => {
                let mut v = self.expr(default, width)?;
                for (g, a) in arms.iter().rev() {
                    v = format!("({} ? {} : {v})", self.expr(g, 0)?, self.expr(a, width)?);
                }
                v
            }
            E::Concat(parts) => {
                let mut v = String::new();
                for p in parts {
                    let val = self.expr(p, 0)?;
                    v = if v.is_empty() {
                        val
                    } else {
                        format!("((Wide({v}) << {}) | {val})", self.width(p)?)
                    };
                }
                v
            }
            E::PartSelect {
                value,
                base,
                width: w,
            } => {
                let v = self.expr(value, 0)?;
                let offset = self.expr(base, 0)?;
                format!(
                    "(({offset})>=128 ? Wide(0) : ((Wide({v}) >> ({offset})) & wide_mask({w})))"
                )
            }
            E::Project {
                value,
                selector: Selector::Slice { low, high },
            } => format!(
                "(({} >> {low}) & wide_mask({}))",
                self.expr(value, 0)?,
                high - low + 1
            ),
            E::MemoryRead { memory, port } => self.read_mem(
                memory.0,
                &self.design.memories[memory.0].comb_reads[*port].address,
            )?,
            _ => return Err(format!("unsupported expression {e:?}")),
        };
        let mask = if width > 64 { "wide_mask" } else { "mask" };
        Ok(format!("(({v}) & {mask}({width}))"))
    }
    fn mem_base(&self, m: usize) -> Result<String, String> {
        if let Some(local) = self.local {
            let slot = local
                .memories
                .iter()
                .position(|&id| id == m)
                .ok_or("cross-family memory dependency")?;
            return Ok(format!("family_mem_base[lane][{slot}]"));
        }
        Ok(self.design.memories[..m]
            .iter()
            .map(|v| v.storage_words() as u64)
            .sum::<u64>()
            .to_string())
    }
    fn read_mem(&self, m: usize, address: &E) -> Result<String, String> {
        let base = self.mem_base(m)?;
        let mem = &self.design.memories[m];
        let depth = mem.depth;
        let addr = self.expr(address, 0)?;
        let lo = format!("f.read_mem({base},{depth},{addr})");
        if mem.width <= 64 {
            return Ok(lo);
        }
        Ok(format!(
            "((Wide(f.read_mem(({base})+{depth},{depth},{addr}))<<64) | {lo})"
        ))
    }
    pub fn assign(&self, t: &SimTarget, v: &E) -> Result<String, String> {
        let (s, l, w) = self.target(t)?;
        let put = if w > 64 { "put_wide" } else { "put" };
        Ok(format!("f.{put}({s},{l},{w},{});\n", self.expr(v, w)?))
    }
    fn reset(&self, id: crate::ResetId) -> Result<String, String> {
        let r = &self.design.resets[id.0];
        Ok(format!(
            "(f.word({}) == {})",
            self.slot(r.signal)?,
            u8::from(r.polarity == HwResetPolarity::ActiveHigh)
        ))
    }
    pub fn edge(&self, resources: &Resources) -> Result<(String, String), String> {
        let mut sample = String::new();
        let mut commit = String::new();
        for (i, &id) in resources.regs.iter().enumerate() {
            let r = &self.design.regs[id];
            let mut val = self.expr(&r.next, r.width)?;
            if let Some((id, rv)) = &r.reset {
                val = format!(
                    "({} ? {} : {val})",
                    self.reset(*id)?,
                    self.expr(rv, r.width)?
                );
            }
            if r.width > 64 {
                writeln!(sample, "Wide next{i} = {val};").unwrap();
                writeln!(
                    commit,
                    "f.put_wide({},0,{},next{i});",
                    self.slot(r.signal)?,
                    r.width
                )
                .unwrap();
                continue;
            }
            writeln!(sample, "Word next{i} = {val};").unwrap();
            writeln!(
                commit,
                "f.word({}) = next{i} & mask({});",
                self.slot(r.signal)?,
                r.width
            )
            .unwrap();
        }
        for (i, &id) in resources.memories.iter().enumerate() {
            let m = &self.design.memories[id];
            for (j, r) in m.sync_reads.iter().enumerate() {
                let (s, l, w) = self.target(&r.target)?;
                writeln!(
                    sample,
                    "bool re{i}_{j} = {}; Wide rd{i}_{j} = {};",
                    self.expr(&r.enable, 0)?,
                    self.read_mem(id, &r.address)?
                )
                .unwrap();
                let put = if w > 64 { "put_wide" } else { "put" };
                writeln!(commit, "if(re{i}_{j}) f.{put}({s},{l},{w},rd{i}_{j});").unwrap();
            }
            for (j, p) in m.writes.iter().enumerate() {
                writeln!(
                    sample,
                    "bool we{i}_{j} = {}; Word wa{i}_{j} = {}; Wide wd{i}_{j} = {};",
                    self.expr(&p.enable, 0)?,
                    self.expr(&p.address, 0)?,
                    self.expr(&p.data, m.width)?
                )
                .unwrap();
                if let Some((e, lanes)) = &p.mask {
                    let w = m.width / lanes;
                    writeln!(
                        sample,
                        "Wide wm{i}_{j} = {}; Wide old{i}_{j} = {};",
                        self.expr(e, *lanes)?,
                        self.read_mem(id, &p.address)?
                    )
                    .unwrap();
                    writeln!(sample,"for(unsigned k=0;k<{lanes};k++) if(!(wm{i}_{j} & (Wide(1)<<k))) {{ Wide bits=wide_mask({w})<<(k*{w}); wd{i}_{j}=(wd{i}_{j}&~bits)|(old{i}_{j}&bits); }}").unwrap();
                }
                let base = self.mem_base(id)?;
                for limb in 0..m.width.div_ceil(64) {
                    let offset = limb * m.depth;
                    let low = limb * 64;
                    let width = (m.width - low).min(64);
                    writeln!(commit,"if(we{i}_{j} && wa{i}_{j}<{}) f.mem[({base}+{offset}+wa{i}_{j})*f.batch+f.b] = Word(wd{i}_{j} >> {low}) & mask({width});",m.depth).unwrap();
                }
            }
        }
        for (i, &id) in resources.assertions.iter().enumerate() {
            let a = &self.design.assertions[id];
            let assert_id = if self.local.is_some() {
                format!("family_assert_id[lane][{i}]")
            } else {
                id.to_string()
            };
            let disabled = a
                .reset_mask
                .map(|id| self.reset(id))
                .transpose()?
                .unwrap_or_else(|| "false".into());
            writeln!(sample,"if(!{disabled} && !({})) atomicMin(f.failure, ((Word(cycle-1)*f.batch + f.b)*ASSERT_COUNT)+{assert_id});",self.expr(&a.condition,0)?).unwrap();
        }
        Ok((sample, commit))
    }
}
