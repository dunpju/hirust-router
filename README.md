# hirust-router

Go 版声明式路由库的 Rust 迁移版 —— 基于 actix-web 4 的**声明式路由注册**属性宏。

完整设计文档（含与 Go 版原项目逐模块对应关系表）：[DESIGN.md](DESIGN.md)

## 宏一览

| 宏 | HTTP 方法 | 对应 Go 版 |
|---|---|---|
| `#[GetMapping]` | GET | `router.Get(...)` |
| `#[PostMapping]` | POST | `router.Post(...)` |
| `#[PutMapping]` | PUT | `router.Put(...)` |
| `#[DeleteMapping]` | DELETE | `router.Delete(...)` |
| `#[HeadMapping]` | HEAD | `router.Head(...)` |
| `#[PatchMapping]` / `#[OptionsMapping]` | PATCH / OPTIONS | `router.Patch(...)` / `AddRoute("OPTIONS", ...)` |

参数：`path`（缺省 `/`，`:id` 自动改写 `{id}`）、`tag`（唯一标识，缺省为方法
完整模块路径 `crate::模块::…::函数名`，如 `demo_server::controllers::login::info`，
重复 panic）、`middleware = {a, b}`（花括号集合或裸路径）、`desc`、
`title` / `front_path` / `is_data_auth`（元数据：标题 / 前端菜单路由 / 数据权限）、
`auth`（缺省继承 分组 > 全局 > false）、`group`（分组完整前缀）、
`cancel_global_prefix` / `cancel_global_api_prefix`。

路由工具函数：`unique(method, path)`（`"METHOD@path"` 唯一键）、
`uni_md5(method, path)`（唯一键 MD5，前端权限码常用）、`search(method, url)`
（按模式查找路由 + 提取参数实际值）、`exist(method, url)`、
`route_table()` / `print_route_table()`。

## 快速开始

```rust
use actix_web::{App, HttpServer, web};
use actix_web::web::{Data, ReqData};
use actix_web::{HttpRequest, Responder};
use hirust_router::GetMapping;

#[GetMapping(
    path = "/info",
    tag = "LoginController.Info",
    middleware = { crate::middlewares::auth::auth, crate::middlewares::auth::my_auth_middleware },
    desc = "用户信息",
    auth = false,
)]
async fn info(
    req: HttpRequest,
    msg: Option<ReqData<Option<UserInfo>>>,
    data: Data<AppState>,
) -> impl Responder { /* ... */ }

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    HttpServer::new(move || {
        App::new()
            .app_data(web::Data::new(AppState::default()))
            .configure(hirust_router::configure) // 一行完成全部声明式路由注册
    })
    .bind(("127.0.0.1", 8080))?
    .run()
    .await
}
```

## 外部路由查找

对应 Go 版 `Trie.Search` / `Routes.Search` / `Routes.Route` / `Routes.Exist`，
`configure` 之后即可按具体 URL（参数段自动提取实际值）查询路由节点：

```rust
if let Some(hit) = hirust_router::search("PUT", "/api/v1/user/42") {
    hit.route.absolute_path;   // "/api/v1/user/{id}"（命中的注册模式）
    hit.route.tag;             // "UserController.Update"
    hit.route.auth;            // 鉴权标记
    hit.params;                // [("id", "42")]
}
hirust_router::exist("GET", "/api/v1/user/42");  // false
```

匹配规则：字面量段精确匹配且优先于参数段；`{id}` / `:id` 匹配任意单个 URL 段；
`{tail:.*}` 匹配余下全部段（尾部通配，排在参数段之后）。

## WebSocket 路由（is_ws）

`RouteEntry` / `RouteInfo` 提供 `is_ws` 元数据字段（对应 Go 版 `IsWs` 属性）：
hirust-router 自身的 Mapping 宏恒为 `false`；配套的
[hirust-wsock](../hirust-wsock)（WebSocket 脚手架，基于 actix-ws）通过
`#[WsMapping]` 向同一 inventory 提交 `is_ws: true` 的条目（`attach` 挂载
actix-ws 握手），从而复用同一套路由表、冲突检测与前缀拼接——路由表中
WS 行的方法列显示为 `GET(WS)`。

## 代理路由（method = "ANY"，0.1.1 起）

配套的 [hirust-gateway](../hirust-gateway) 用 `#[ProxyMapping]` 向同一 inventory 提交
`method: "ANY"` 的条目：资源不限定方法，由挂在上面的处理函数区分。hirust-router 为此做的事：

- `ANY` 不受方法白名单约束（常量 `hirust_router::PROXY_METHOD`），路由表里方法列显示 `ANY(Proxy)`；
- `ANY` 路由排在全部普通路由**之后**注册，彼此按具体程度降序——本地路由（包括以非 ASCII 字符开头的路径）
  优先命中；同一条路径上既有本地路由又有 `ANY` 路由时挂同一个资源，本地声明的方法归本地，其余归 `ANY`；
- `search` / `exist` 看得见 `ANY` 路由，规则与请求分发一致。

自己提交 `ANY` 条目时，`attach` 用 `web::route()`（不限定方法）挂处理函数。

## Workspace 结构

- `crates/hirust-router-macro` — proc-macro：参数解析 + 代码生成
- `crates/hirust-router` — runtime：`configure`/分组/中间件/冲突检测/路由表
- `examples/demo-server` — 完整示例（登录/用户控制器、中间件、鉴权、分组）

## 运行示例

```
cargo run -p demo-server
```

启动时打印路由表（对应 Go 版 `GetRoutes().ForEach`）：

```
METHOD  PATH                    TAG                       AUTH   MIDDLEWARE
POST    /api/v1/login           LoginController.Login     false
GET     /api/v1/info            LoginController.Info      false  crate::middlewares::auth::auth,...
...
```
