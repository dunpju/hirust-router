//! 前缀树 —— 对应 Go 版 `router/Trie.go` + `router/Node.go`。
//!
//! 双重职责（与 Go 版一致）：
//! 1. **注册期冲突检测**：`insert` 时 `(method, absolutePath)` 终端已存在
//!    直接 `panic("... already exist")`；
//! 2. **运行期路由查找**：`search(method, url)` 按注册模式匹配具体 URL，
//!    参数段（`:id` / `{id}`）提取实际值 —— 对应 Go
//!    `Trie.Search` / `Routes.Search` / `Routes.Route` / `Routes.Exist`。
//!
//! 匹配规则：
//! - 字面量段精确匹配；参数段匹配任意**单个** URL 段；
//! - 尾部通配 `{name:.*}`（或 Go 风格的 `:name.*`）匹配余下**全部**路径段，至少一段，
//!   只能出现在模式的最后一段；具名正则参数（`{id:\d+}`）按普通参数段处理；
//! - 同一位置同时存在字面量子节点、参数子节点与尾部通配时，**字面量优先、参数段次之、尾部通配兜底**
//!   （`/user/list` 优先命中字面量，`/user/42` 走参数段，`/user/42/orders` 落到尾部通配）；
//! - `:id` 与 `{id}` 等价；同一位置的参数段共享节点，
//!   参数名以首次注册为准（与 Go 版 ParamMap 行为一致）。
//!
//! 方法为 `ANY` 的路由（代理路由，见 `registry::PROXY_METHOD`）单独有一棵树：`search` 在请求方法自己的
//! 树里找不到时回退到它，规则见 [`Trie::search`]。

use std::collections::BTreeMap;

use crate::registry::PROXY_METHOD;

/// 查找结果：命中节点携带的负载、按出现顺序提取的路径参数，以及命中的注册模式。
pub struct Match<'a, T> {
    pub value: &'a T,
    /// `(参数名, 实际值)`，如注册 `/user/{id}` 匹配 `/user/42` → `[("id", "42")]`；
    /// 尾部通配的值是余下的整段路径，如注册 `/user/{tail:.*}` 匹配 `/user/a/b` → `[("tail", "a/b")]`
    pub params: Vec<(String, String)>,
    /// 命中的注册模式，如 `/user/{tail:.*}`
    pub pattern: &'a str,
}

#[derive(Debug)]
enum Segment {
    Literal(String),
    Param(String),
    /// 尾部通配 `{name:.*}` / `:name.*`，携带参数名。
    Tail(String),
}

/// Go 风格的 `:id` / `:name.*`：以 `.*` 结尾的是尾部通配，其余是参数段。
fn colon_param(name: &str) -> Segment {
    match name.strip_suffix(".*") {
        Some(name) => Segment::Tail(name.to_string()),
        None => Segment::Param(name.to_string()),
    }
}

/// actix 风格的 `{id}` / `{id:\d+}` / `{name:.*}`：名字与正则以 `:` 相隔，正则是 `.*` 的才是尾部通配。
fn brace_param(inner: &str) -> Segment {
    match inner.split_once(':') {
        Some((name, ".*")) => Segment::Tail(name.to_string()),
        Some((name, _)) => Segment::Param(name.to_string()),
        None => Segment::Param(inner.to_string()),
    }
}

/// 按 `/` 切分路径段，`:x` / `{x}` 解析为参数段，`{x:.*}` / `:x.*` 解析为尾部通配。参数名不含正则部分。
fn parse(path: &str) -> Vec<Segment> {
    let mut segments = Vec::new();
    for segment in path.split('/') {
        if segment.is_empty() {
            continue;
        }
        if let Some(name) = segment.strip_prefix(':') {
            segments.push(colon_param(name));
        } else if let Some(inner) = segment.strip_prefix('{') {
            let inner = inner.strip_suffix('}').unwrap_or(inner);
            segments.push(brace_param(inner));
        } else {
            segments.push(Segment::Literal(segment.to_string()));
        }
    }
    segments
}

/// 一条路径的具体程度，用来给 `ANY` 路由排序，可以直接比较：越小越具体。
///
/// 逐段比较：字面量段（0）比参数段（1）具体，参数段比尾部通配（2）具体；前缀相同的路径，短的那个在前
/// （`/api/v1` 排在 `/api/v1/{tail:.*}` 之前）。
pub(crate) fn specificity(path: &str) -> Vec<(u8, String)> {
    parse(path)
        .into_iter()
        .map(|segment| match segment {
            Segment::Literal(literal) => (0, literal),
            Segment::Param(_) => (1, String::new()),
            Segment::Tail(_) => (2, String::new()),
        })
        .collect()
}

/// 终端负载：有路由在此节点结束（对应 Go Node.Route + isEnd），连同它的注册模式。
struct Terminal<T> {
    pattern: String,
    value: T,
}

struct Node<T> {
    /// 字面量子段 -> 子节点
    children: BTreeMap<String, Node<T>>,
    /// 参数段子节点：`(参数名, 子节点)`
    param_child: Option<(String, Box<Node<T>>)>,
    /// 尾部通配子节点：`(参数名, 子节点)`。它只能是一段路径的最后一段，所以子节点不再往下分。
    tail_child: Option<(String, Box<Node<T>>)>,
    terminal: Option<Terminal<T>>,
}

impl<T> Default for Node<T> {
    fn default() -> Self {
        Self {
            children: BTreeMap::new(),
            param_child: None,
            tail_child: None,
            terminal: None,
        }
    }
}

/// 以 HTTP 方法为根的前缀树，泛型 `T` 为节点负载
/// （registry 中承载路由表索引 `usize`，对应 Go Node.Route 指向的 Route）。
pub struct Trie<T> {
    roots: BTreeMap<String, Node<T>>,
}

impl<T> Default for Trie<T> {
    fn default() -> Self {
        Self {
            roots: BTreeMap::new(),
        }
    }
}

impl<T> Trie<T> {
    pub fn new() -> Self {
        Self::default()
    }

    /// 插入注册模式（参数段以 `:x` / `{x}` 书写，尾部通配以 `{x:.*}` 书写）。
    /// `(method, path)` 终端已存在时 panic —— 错误信息与 Go 版同款。
    /// 尾部通配后面还有路径段时也 panic：那样的模式永远匹配不到。
    pub fn insert(&mut self, method: &str, path: &str, value: T) {
        let method = method.to_uppercase();
        let segments = parse(path);
        if tail_is_not_last(&segments) {
            panic!(
                "hirust-router: route {}:{} error, the tail wildcard must be the last segment",
                method, path
            );
        }
        let mut node = self.roots.entry(method.clone()).or_default();
        for segment in segments {
            node = match segment {
                Segment::Literal(literal) => node.children.entry(literal).or_default(),
                Segment::Param(name) => {
                    let child = node
                        .param_child
                        .get_or_insert_with(|| (name, Box::default()));
                    &mut child.1
                }
                Segment::Tail(name) => {
                    let child = node
                        .tail_child
                        .get_or_insert_with(|| (name, Box::default()));
                    &mut child.1
                }
            };
        }
        if node.terminal.is_some() {
            panic!("hirust-router: route {}:{} already exist", method, path);
        }
        node.terminal = Some(Terminal {
            pattern: path.to_string(),
            value,
        });
    }

    /// 注册模式是否已存在（按模式本身比对，非 URL 匹配；对应 Go Trie.Has）。
    pub fn has(&self, method: &str, path: &str) -> bool {
        let Some(mut node) = self.roots.get(&method.to_uppercase()) else {
            return false;
        };
        for segment in parse(path) {
            node = match segment {
                Segment::Literal(literal) => match node.children.get(&literal) {
                    Some(child) => child,
                    None => return false,
                },
                Segment::Param(_) => match &node.param_child {
                    Some((_, child)) => child,
                    None => return false,
                },
                Segment::Tail(_) => match &node.tail_child {
                    Some((_, child)) => child,
                    None => return false,
                },
            };
        }
        node.terminal.is_some()
    }

    /// 已有的方法根（大写）。
    pub fn methods(&self) -> impl Iterator<Item = &str> {
        self.roots.keys().map(String::as_str)
    }

    /// 只在 `method` 自己的树里按具体 URL 查找，不回退到 `ANY`。
    pub fn search_in<'a>(&'a self, method: &str, url: &str) -> Option<Match<'a, T>> {
        let root = self.roots.get(&method.to_uppercase())?;
        let segments: Vec<&str> = url
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect();
        let (terminal, params) = match_node(root, &segments)?;
        Some(Match {
            value: &terminal.value,
            params,
            pattern: &terminal.pattern,
        })
    }

    /// 按具体 URL 查找（参数段提取实际值；对应 Go Trie.Search）。方法为 `ANY` 的代理路由也看得见。
    ///
    /// 规则与请求分发一致：actix 按路径认领请求，第一个路径匹配的资源处理它，方法不符时由它回 405。
    /// 1. 先在 `method` 自己的树里找；
    /// 2. 没找到时，如果**别的方法的普通路由**匹配了这个路径，而那条路径上没有挂 `ANY` 路由，返回 `None`——
    ///    这种请求会被那个资源以 405 接住，到不了代理路由；
    /// 3. 否则到 `ANY` 的树里找。
    pub fn search<'a>(&'a self, method: &str, url: &str) -> Option<Match<'a, T>> {
        if let Some(hit) = self.search_in(method, url) {
            return Some(hit);
        }
        let method = method.to_uppercase();
        if method == PROXY_METHOD {
            return None;
        }
        let claimed_by_another_method = self
            .methods()
            .filter(|other| *other != method && *other != PROXY_METHOD)
            .filter_map(|other| self.search_in(other, url))
            .any(|hit| !self.has(PROXY_METHOD, hit.pattern));
        if claimed_by_another_method {
            return None;
        }
        self.search_in(PROXY_METHOD, url)
    }
}

/// 尾部通配没有出现在最后一段。
fn tail_is_not_last(segments: &[Segment]) -> bool {
    let Some(last) = segments.len().checked_sub(1) else {
        return false;
    };
    segments[..last]
        .iter()
        .any(|segment| matches!(segment, Segment::Tail(_)))
}

/// 递归匹配的命中结果：终端连同按出现顺序提取的参数。
type NodeMatch<'a, T> = (&'a Terminal<T>, Vec<(String, String)>);

/// 递归匹配：字面量优先，参数段次之，尾部通配兜底；段耗尽时命中终端。
fn match_node<'a, T>(node: &'a Node<T>, segments: &[&str]) -> Option<NodeMatch<'a, T>> {
    if segments.is_empty() {
        return node
            .terminal
            .as_ref()
            .map(|terminal| (terminal, Vec::new()));
    }
    let (head, rest) = (segments[0], &segments[1..]);
    // ① 字面量子节点优先
    if let Some(child) = node.children.get(head) {
        if let Some(found) = match_node(child, rest) {
            return Some(found);
        }
    }
    // ② 参数段子节点：当前段提取为参数值
    if let Some((name, child)) = &node.param_child {
        if let Some((terminal, mut params)) = match_node(child, rest) {
            params.insert(0, (name.clone(), head.to_string()));
            return Some((terminal, params));
        }
    }
    // ③ 尾部通配兜底：余下的段全部作为参数值，至少要有一段
    if let Some((name, child)) = &node.tail_child {
        if let Some(terminal) = child.terminal.as_ref() {
            return Some((terminal, vec![(name.clone(), segments.join("/"))]));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_with_params() {
        let mut trie = Trie::new();
        trie.insert("HEAD", "/y1/y2/y3/head_test/{id}/{name}", "two");
        trie.insert("HEAD", "/y1/y2/y3/head_test/{id}/{name}/tt", "three");

        let hit = trie.search("HEAD", "/y1/y2/y3/head_test/1/gg").unwrap();
        assert_eq!(*hit.value, "two");
        assert_eq!(
            hit.params,
            vec![
                ("id".to_string(), "1".to_string()),
                ("name".to_string(), "gg".to_string())
            ]
        );

        let hit = trie.search("HEAD", "/y1/y2/y3/head_test/1/gg/tt").unwrap();
        assert_eq!(*hit.value, "three");

        // 参数个数不足 / 方法不匹配 → 未命中
        assert!(trie.search("HEAD", "/y1/y2/y3/head_test/1").is_none());
        assert!(trie.search("GET", "/y1/y2/y3/head_test/1/gg").is_none());
        // 超出模式长度 → 未命中
        assert!(trie
            .search("HEAD", "/y1/y2/y3/head_test/1/gg/tt/extra")
            .is_none());
    }

    #[test]
    fn colon_and_brace_equivalent() {
        let mut trie = Trie::new();
        trie.insert("GET", "/user/:id", 1);
        assert!(trie.has("GET", "/user/{id}"));
        assert!(
            trie.has("GET", "/user/:uid"),
            "同位置参数段共享节点（名字首个注册者生效）"
        );
        let hit = trie.search("GET", "/user/42").unwrap();
        assert_eq!(hit.params, vec![("id".to_string(), "42".to_string())]);
    }

    #[test]
    fn literal_preferred_over_param() {
        let mut trie = Trie::new();
        trie.insert("GET", "/user/list", "literal");
        trie.insert("GET", "/user/{id}", "param");
        assert_eq!(*trie.search("GET", "/user/list").unwrap().value, "literal");
        assert_eq!(*trie.search("GET", "/user/42").unwrap().value, "param");
    }

    #[test]
    fn root_path_and_trailing_slash() {
        let mut trie = Trie::new();
        trie.insert("GET", "/", "root");
        assert!(trie.search("GET", "/").is_some());
        assert!(trie.search("GET", "").is_some());
        trie.insert("GET", "/ping", "ping");
        assert_eq!(*trie.search("GET", "/ping/").unwrap().value, "ping");
    }

    #[test]
    #[should_panic(expected = "already exist")]
    fn duplicate_route_panics() {
        let mut trie = Trie::new();
        trie.insert("GET", "/a", 1);
        trie.insert("GET", "/a", 2);
    }

    #[test]
    #[should_panic(expected = "already exist")]
    fn duplicate_same_shape_params_panic() {
        let mut trie = Trie::new();
        trie.insert("GET", "/user/{id}", 1);
        // 同位置参数段共享节点 → 终端冲突（与 Go 版 ParamMap 行为一致）
        trie.insert("GET", "/user/{name}", 2);
    }

    #[test]
    fn tail_wildcard_swallows_the_rest_of_the_path() {
        let mut trie = Trie::new();
        trie.insert("ANY", "/user/{tail:.*}", "proxy");
        trie.insert("ANY", "/user/{id}", "param");

        // 参数段比尾部通配具体：只多一段时归参数段，多出多段才落到尾部通配。
        let hit = trie.search("ANY", "/user/42").unwrap();
        assert_eq!(*hit.value, "param");
        let hit = trie.search("ANY", "/user/a/b").unwrap();
        assert_eq!(*hit.value, "proxy");
        assert_eq!(hit.params, vec![("tail".to_string(), "a/b".to_string())]);
        assert_eq!(hit.pattern, "/user/{tail:.*}");
        // 尾部通配至少要有一段。
        assert!(trie.search("ANY", "/user").is_none());
        // Go 风格的写法等价。
        assert!(trie.has("ANY", "/user/:rest.*"));
    }

    #[test]
    fn any_routes_are_visible_to_every_method_after_their_own() {
        let mut trie = Trie::new();
        trie.insert("GET", "/user/list", "local");
        trie.insert("GET", "/x", "mixed-local");
        trie.insert("ANY", "/x", "mixed-proxy");
        trie.insert("ANY", "/user/{tail:.*}", "proxy");

        // 自己的方法优先。
        assert_eq!(*trie.search("GET", "/user/list").unwrap().value, "local");
        // 别的方法的普通路由匹配了这个路径，而这条路径上没有 ANY 路由：到不了代理路由。
        assert!(trie.search("POST", "/user/list").is_none());
        // 其余情况回退到 ANY。
        assert_eq!(*trie.search("POST", "/user/other").unwrap().value, "proxy");
        assert_eq!(*trie.search("PUT", "/user/a/b/c").unwrap().value, "proxy");
        // 同一条路径上挂了 ANY 路由（同一个资源）：别的方法的请求归它。
        assert_eq!(*trie.search("POST", "/x").unwrap().value, "mixed-proxy");
        // 方法写成 ANY：只查 ANY 的树。
        assert_eq!(*trie.search("any", "/user/list").unwrap().value, "proxy");
    }

    #[test]
    #[should_panic(expected = "the tail wildcard must be the last segment")]
    fn a_tail_wildcard_must_be_last() {
        let mut trie = Trie::new();
        trie.insert("ANY", "/a/{tail:.*}/b", 1);
    }

    #[test]
    fn specificity_puts_the_more_literal_path_first() {
        let mut paths = vec![
            "/api/{tail:.*}",
            "/api/{id}/orders",
            "/api/v1/{tail:.*}",
            "/api/v1",
        ];
        paths.sort_by_key(|path| specificity(path));
        assert_eq!(
            paths,
            [
                "/api/v1",
                "/api/v1/{tail:.*}",
                "/api/{id}/orders",
                "/api/{tail:.*}"
            ]
        );
    }
}
