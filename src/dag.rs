use crate::engine::Step;
use std::collections::{BTreeMap, HashMap, HashSet};

pub fn node_id(step: &Step, idx: usize) -> String {
    step.id.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| format!("n{idx}"))
}

#[derive(Debug)]
pub struct GraphInfo {
    pub ids: Vec<String>,
    pub preds: Vec<Vec<usize>>,
    pub topo_order: Vec<usize>,
}

/// 校验工作流图：ID 唯一、边指向存在、无自环、无环依赖，返回拓扑序与父节点表
pub fn validate_graph(steps: &[Step]) -> Result<GraphInfo, String> {
    if steps.is_empty() { return Err("工作流至少需要一个步骤节点".into()); }
    let mut ids = Vec::with_capacity(steps.len());
    let mut seen = HashSet::new();
    for (i, s) in steps.iter().enumerate() {
        let id = node_id(s, i);
        if !seen.insert(id.clone()) { return Err(format!("节点 ID 重复: {id}")); }
        ids.push(id);
    }
    let id_to_idx: HashMap<String, usize> = ids.iter().enumerate().map(|(i, id)| (id.clone(), i)).collect();
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); steps.len()];
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); steps.len()];

    for (i, s) in steps.iter().enumerate() {
        let targets: Vec<usize> = match &s.next {
            None => {
                // 未显式设置 next：兼容原线性串联到下一个节点
                if i + 1 < steps.len() { vec![i + 1] } else { vec![] }
            }
            Some(list) => {
                let mut v = Vec::new();
                for t in list {
                    let ti = *id_to_idx.get(t).ok_or_else(|| format!("节点「{}」的 next 指向不存在的节点 ID「{t}」", s.name))?;
                    if ti == i { return Err(format!("节点「{}」不能连线到自己（自环）", s.name)); }
                    if !v.contains(&ti) { v.push(ti); }
                }
                v
            }
        };
        for ti in targets {
            adj[i].push(ti);
            preds[ti].push(i);
        }
    }

    // Kahn 拓扑排序检测环
    let mut indeg: Vec<usize> = preds.iter().map(|p| p.len()).collect();
    let mut ready: Vec<usize> = (0..steps.len()).filter(|i| indeg[*i] == 0).collect();
    ready.sort();
    let mut topo = Vec::with_capacity(steps.len());
    while !ready.is_empty() {
        let cur = ready.remove(0);
        topo.push(cur);
        let mut next_ready = Vec::new();
        for &nx in &adj[cur] {
            indeg[nx] -= 1;
            if indeg[nx] == 0 { next_ready.push(nx); }
        }
        ready.extend(next_ready);
        ready.sort();
    }
    if topo.len() != steps.len() {
        let cycle_names: Vec<&str> = (0..steps.len()).filter(|i| !topo.contains(i)).map(|i| steps[i].name.as_str()).collect();
        return Err(format!("工作流存在环形依赖（闭环连线），涉及节点：{}", cycle_names.join("、 ")));
    }
    Ok(GraphInfo { ids, preds, topo_order: topo })
}

// ───────── 轻量条件表达式解析与求值（支持 params.X / branch / success() / failed() / always()，==, !=, &&, ||, !, 括号）─────────

#[derive(Debug, Clone, PartialEq)]
enum Expr {
    Bool(bool),
    Eq(Box<Expr>, Box<Expr>, bool), // is_eq
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Var(String),
    Call(String),
}

pub fn normalize_condition(raw: &str) -> String {
    let t = raw.trim();
    if let Some(inner) = t.strip_prefix("${{").and_then(|s| s.strip_suffix("}}")) { inner.trim().to_string() }
    else if let Some(inner) = t.strip_prefix("${").and_then(|s| s.strip_suffix('}')) { inner.trim().to_string() }
    else { t.to_string() }
}

pub fn validate_condition(raw: &str) -> Result<(), String> { parse_condition(raw).map(|_| ()) }

pub fn parse_condition(raw: &str) -> Result<Expr, String> {
    let s = normalize_condition(raw);
    if s.trim().is_empty() { return Ok(Expr::Bool(true)); }
    let tokens = tokenize(&s)?;
    let mut p = Parser { tokens, pos: 0 };
    let e = p.or_expr()?;
    if p.pos < p.tokens.len() { return Err(format!("条件表达式多余字符: {:?}", p.tokens[p.pos])); }
    Ok(e)
}

#[derive(Debug, Clone, PartialEq)]
enum Tok { Id(String), Str(String), Sym(String) }

fn tokenize(s: &str) -> Result<Vec<Tok>, String> {
    let mut out = Vec::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() { i += 1; continue; }
        if c == '\'' || c == '"' {
            let q = c; i += 1;
            let mut buf = String::new();
            while i < chars.len() && chars[i] != q {
                if chars[i] == '\\' && i + 1 < chars.len() { i += 1; buf.push(chars[i]); i += 1; continue; }
                buf.push(chars[i]); i += 1;
            }
            if i >= chars.len() { return Err("条件表达式字符串引号未闭合".into()); }
            i += 1;
            out.push(Tok::Str(buf));
            continue;
        }
        if i + 1 < chars.len() {
            let two: String = chars[i..i + 2].iter().collect();
            if ["==", "!=", "&&", "||"].contains(&two.as_str()) { out.push(Tok::Sym(two)); i += 2; continue; }
        }
        if ["!", "(", ")"].contains(&c.to_string().as_str()) { out.push(Tok::Sym(c.to_string())); i += 1; continue; }
        if c.is_alphanumeric() || c == '_' || c == '.' || c == '-' {
            let mut buf = String::new();
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '.' || chars[i] == '-' || chars[i] == '$') {
                buf.push(chars[i]); i += 1;
            }
            out.push(Tok::Id(buf));
            continue;
        }
        return Err(format!("条件表达式包含无法识别的符号 '{c}'"));
    }
    Ok(out)
}

struct Parser { tokens: Vec<Tok>, pos: usize }
impl Parser {
    fn peek_sym(&self, s: &str) -> bool { self.tokens.get(self.pos).map(|t| matches!(t, Tok::Sym(x) if x == s)).unwrap_or(false) }
    fn or_expr(&mut self) -> Result<Expr, String> {
        let mut left = self.and_expr()?;
        while self.peek_sym("||") {
            self.pos += 1;
            let right = self.and_expr()?;
            left = Expr::Or(Box::new(left), Box::new(right));
        }
        Ok(left)
    }
    fn and_expr(&mut self) -> Result<Expr, String> {
        let mut left = self.unary()?;
        while self.peek_sym("&&") {
            self.pos += 1;
            let right = self.unary()?;
            left = Expr::And(Box::new(left), Box::new(right));
        }
        Ok(left)
    }
    fn unary(&mut self) -> Result<Expr, String> {
        if self.peek_sym("!") { self.pos += 1; return Ok(Expr::Not(Box::new(self.unary()?))); }
        self.primary()
    }
    fn primary(&mut self) -> Result<Expr, String> {
        if self.peek_sym("(") {
            self.pos += 1;
            let e = self.or_expr()?;
            if !self.peek_sym(")") { return Err("条件表达式缺少右括号 ')'".into()); }
            self.pos += 1;
            return self.compare_tail(e);
        }
        let t = self.tokens.get(self.pos).cloned().ok_or("条件表达式意外结束")?;
        self.pos += 1;
        let base = match t {
            Tok::Str(s) => Expr::Var(format!("__lit__{s}")),
            Tok::Id(id) => {
                // 函数调用如 success()
                if self.peek_sym("(") {
                    self.pos += 1;
                    if !self.peek_sym(")") { return Err(format!("函数 {id} 不支持参数")); }
                    self.pos += 1;
                    match id.as_str() {
                        "success" | "failed" | "always" => Expr::Call(id),
                        other => return Err(format!("不支持的函数 {other}()，可用 success()/failed()/always()")),
                    }
                } else { Expr::Var(id) }
            }
            _ => return Err("条件表达式此处应为变量、字符串或比较式".into()),
        };
        self.compare_tail(base)
    }
    fn compare_tail(&mut self, left: Expr) -> Result<Expr, String> {
        if self.peek_sym("==") || self.peek_sym("!=") {
            let is_eq = self.peek_sym("==");
            self.pos += 1;
            let right = match self.tokens.get(self.pos).cloned() {
                Some(Tok::Str(s)) => { self.pos += 1; Expr::Var(format!("__lit__{s}")) }
                Some(Tok::Id(id)) => { self.pos += 1; Expr::Var(id) }
                _ => return Err("== / != 右侧应为字符串字面量或参数名".into()),
            };
            return Ok(Expr::Eq(Box::new(left), Box::new(right), is_eq));
        }
        Ok(left)
    }
}

pub fn eval_condition(raw: &str, params: &BTreeMap<String, String>, branch: &str, upstream_failed: bool) -> Result<bool, String> {
    let ast = parse_condition(raw)?;
    eval_ast(&ast, params, branch, upstream_failed)
}

fn val_of(e: &Expr, params: &BTreeMap<String, String>, branch: &str, upstream_failed: bool) -> String {
    match e {
        Expr::Bool(b) => b.to_string(),
        Expr::Var(name) => {
            if let Some(lit) = name.strip_prefix("__lit__") { return lit.to_string(); }
            match name.as_str() {
                "true" => "true".into(),
                "false" => "false".into(),
                "branch" | "BRANCH" => branch.to_string(),
                _ => {
                    if let Some(k) = name.strip_prefix("params.").or_else(|| name.strip_prefix("inputs.")).or_else(|| name.strip_prefix("vars.")).or_else(|| name.strip_prefix("$")) {
                        params.get(k).cloned().or_else(|| if k.eq_ignore_ascii_case("branch") { Some(branch.to_string()) } else { None }).unwrap_or_default()
                    } else {
                        params.get(name).cloned().unwrap_or_default()
                    }
                }
            }
        }
        _ => eval_ast(e, params, branch, upstream_failed).unwrap_or(false).to_string(),
    }
}

fn eval_ast(e: &Expr, params: &BTreeMap<String, String>, branch: &str, upstream_failed: bool) -> Result<bool, String> {
    match e {
        Expr::Bool(b) => Ok(*b),
        Expr::Var(n) => Ok(val_of(e, params, branch, upstream_failed) == "true"),
        Expr::Call(c) => Ok(match c.as_str() { "success" => !upstream_failed, "failed" => upstream_failed, _ => true }),
        Expr::Not(x) => Ok(!eval_ast(x, params, branch, upstream_failed)?),
        Expr::And(a, b) => Ok(eval_ast(a, params, branch, upstream_failed)? && eval_ast(b, params, branch, upstream_failed)?),
        Expr::Or(a, b) => Ok(eval_ast(a, params, branch, upstream_failed)? || eval_ast(b, params, branch, upstream_failed)?),
        Expr::Eq(a, b, is_eq) => Ok((val_of(a, params, branch, upstream_failed) == val_of(b, params, branch, upstream_failed)) == *is_eq),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(name: &str, next: Option<Vec<&str>>) -> Step {
        Step {
            name: name.into(), kind: "shell".into(), id: Some(name.into()),
            next: next.map(|v| v.into_iter().map(String::from).collect()),
            if_expr: None, timeout_secs: None, retries: None, continue_on_error: None, position: None,
            group: None, target: None, cmd: Some("echo".into()), action_id: None, openapi: None, services: None, base_url: None, script: None, image: None, approvers: None,
            server_id: None, local: None, remote_dir: None, shell: None, plugin_params: None,
        }
    }

    #[test]
    fn diamond_dag_and_cycle_detection() {
        // root -> A, B -> join（分叉 + 汇合）
        let steps = vec![
            mk("root", Some(vec!["a", "b"])),
            mk("a", Some(vec!["join"])),
            mk("b", Some(vec!["join"])),
            mk("join", Some(vec![])),
        ];
        let g = validate_graph(&steps).unwrap();
        assert_eq!(g.preds[3].len(), 2, "join 有两个上游父节点");
        assert_eq!(g.topo_order[0], 0);
        assert_eq!(*g.topo_order.last().unwrap(), 3);

        let cyc = vec![mk("x", Some(vec!["y"])), mk("y", Some(vec!["x"]))];
        assert!(validate_graph(&cyc).unwrap_err().contains("环形依赖"));

        // 线性兼容（next 全 None）
        let lin = vec![mk("1", None), mk("2", None)];
        let lg = validate_graph(&lin).unwrap();
        assert_eq!(lg.topo_order, vec![0, 1]);
    }

    #[test]
    fn condition_eval_variants() {
        let mut p = BTreeMap::new();
        p.insert("ENV".into(), "test".to_string());
        assert!(eval_condition("params.ENV == 'test'", &p, "main", false).unwrap());
        assert!(!eval_condition("params.ENV != 'test'", &p, "main", false).unwrap());
        assert!(eval_condition("${{ params.ENV == 'test' && branch == 'main' }}", &p, "main", false).unwrap());
        assert!(eval_condition("success() || failed()", &p, "main", true).unwrap());
        assert!(eval_condition("! (params.ENV == 'prod')", &p, "main", false).unwrap());
        assert!(validate_condition("params.ENV == ").is_err());
    }

    #[test]
    fn condition_eval_inputs_alias_and_branch() {
        let mut p = BTreeMap::new();
        p.insert("ENV".into(), "prod".to_string());
        assert!(eval_condition("inputs.ENV == 'prod'", &p, "main", false).unwrap());
        assert!(eval_condition("${{ inputs.ENV != 'test' }}", &p, "main", false).unwrap());
        assert!(eval_condition("${params.ENV == 'prod'}", &p, "main", false).unwrap());
        assert!(eval_condition("inputs.BRANCH == 'main'", &p, "main", false).unwrap());
        assert!(!eval_condition("inputs.ENV == 'test'", &p, "main", false).unwrap());
    }
}
