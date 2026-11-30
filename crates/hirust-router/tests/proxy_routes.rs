//! `method: "ANY"` 的代理路由 —— hirust-gateway 的 `#[ProxyMapping]` 提交的条目。
//!
//! 三件事（DESIGN.md §4.2）：
//! - `ANY` 能通过方法白名单，路由表里显示 `ANY(Proxy)`；
//! - 注册顺序：`ANY` 路由排在全部普通路由之后，彼此按具体程度降序；同一条路径上与普通路由挂同一个资源；
//! - `search` / `exist` 看得见代理路由，并与请求分发一致。
//!
//! registry 的计划与路由表是进程级的（`OnceLock`），所以这些断言放在同一个测试函数里。
//! inventory 提交的值必须是常量，`attach` 只能是函数项：每条路由配一个挂载函数。

use actix_web::http::StatusCode;
use actix_web::{test, web, App, Resource};

/// 一个只回自己 tag 的处理函数。
macro_rules! echo_tag {
    ($name:ident, $tag:literal) => {
        async fn $name() -> &'static str {
            $tag
        }
    };
}

echo_tag!(local_list, "Local.UserList");
echo_tag!(local_settings, "Local.UserSettings");
echo_tag!(local_x, "Local.X");
echo_tag!(proxy_user, "Proxy.User");
echo_tag!(proxy_api, "Proxy.Api");
echo_tag!(proxy_api_v1, "Proxy.ApiV1");
echo_tag!(proxy_x, "Proxy.X");

/// 只挂 GET。
macro_rules! attach_get {
    ($name:ident, $handler:ident) => {
        fn $name(res: Resource) -> Resource {
            res.route(web::get().to($handler))
        }
    };
}

/// 不限定方法。
macro_rules! attach_any {
    ($name:ident, $handler:ident) => {
        fn $name(res: Resource) -> Resource {
            res.route(web::route().to($handler))
        }
    };
}

attach_get!(attach_list, local_list);
attach_get!(attach_settings, local_settings);
attach_get!(attach_local_x, local_x);
attach_any!(attach_user, proxy_user);
attach_any!(attach_api, proxy_api);
attach_any!(attach_api_v1, proxy_api_v1);
attach_any!(attach_proxy_x, proxy_x);

macro_rules! submit {
    ($method:literal, $path:literal, $tag:literal, $line:literal, $attach:ident) => {
        hirust_router::__inventory::submit! {
            hirust_router::route::RouteEntry {
                method: $method,
                path: $path,
                tag: $tag,
                desc: "",
                title: "",
                front_path: "",
                is_data_auth: None,
                auth: None,
                group: "",
                middleware_names: &[],
                cancel_global_prefix: false,
                cancel_global_api_prefix: false,
                order: ($line, "proxy_routes"),
                attach: $attach,
                is_ws: false,
            }
        }
    };
}

// 以非 ASCII 字符开头的路径：按字节排序它排在 /user/{tail:.*} 之后，靠「ANY 最后注册」才不被吞掉。
submit!("GET", "/user/list", "Local.UserList", 1, attach_list);
submit!(
    "GET",
    "/user/设置",
    "Local.UserSettings",
    2,
    attach_settings
);
submit!("ANY", "/user/{tail:.*}", "Proxy.User", 3, attach_user);
// 两条 ANY 路由前缀重叠：更具体的 /api/v1/{tail:.*} 要先注册。
submit!("ANY", "/api/{tail:.*}", "Proxy.Api", 4, attach_api);
submit!("ANY", "/api/v1/{tail:.*}", "Proxy.ApiV1", 5, attach_api_v1);
// 同一条路径上既有本地路由又有代理路由。
submit!("GET", "/x", "Local.X", 6, attach_local_x);
submit!("ANY", "/x", "Proxy.X", 7, attach_proxy_x);

/// 对已经初始化好的 `app` 发一个请求，返回状态码与响应体。
macro_rules! call {
    ($app:expr, $method:ident, $uri:expr) => {{
        let response =
            test::call_service(&$app, test::TestRequest::$method().uri($uri).to_request()).await;
        let status = response.status();
        (
            status,
            String::from_utf8_lossy(&test::read_body(response).await).into_owned(),
        )
    }};
}

#[actix_web::test]
async fn any_routes_register_after_local_routes_and_stay_visible_to_search() {
    let app = test::init_service(App::new().configure(hirust_router::configure)).await;

    // 本地路由优先，包括以非 ASCII 字符开头的路径。
    assert_eq!(call!(app, get, "/user/list").1, "Local.UserList");
    assert_eq!(
        call!(app, get, "/user/%E8%AE%BE%E7%BD%AE").1,
        "Local.UserSettings"
    );
    // 其余的落到代理路由，不限方法。
    assert_eq!(call!(app, get, "/user/other").1, "Proxy.User");
    assert_eq!(call!(app, post, "/user/a/b").1, "Proxy.User");
    // 本地资源按路径认领请求：它没声明的方法回 405，不落到代理路由。
    assert_eq!(
        call!(app, post, "/user/list").0,
        StatusCode::METHOD_NOT_ALLOWED
    );
    // ANY 路由之间按具体程度降序：/api/v1/{tail:.*} 排在 /api/{tail:.*} 之前。
    assert_eq!(call!(app, get, "/api/v1/x/y").1, "Proxy.ApiV1");
    assert_eq!(call!(app, get, "/api/other").1, "Proxy.Api");
    // 同一条路径上：GET 归本地，其余方法归代理。
    assert_eq!(call!(app, get, "/x").1, "Local.X");
    assert_eq!(call!(app, post, "/x").1, "Proxy.X");
    // 都没命中。
    assert_eq!(call!(app, get, "/nope").0, StatusCode::NOT_FOUND);

    // 路由表：代理路由的方法列显示 ANY(Proxy)。
    let table = hirust_router::route_table();
    let row = |tag: &str| {
        table
            .iter()
            .find(|route| route.tag == tag)
            .map(|route| route.to_row())
            .unwrap_or_default()
    };
    assert!(
        row("Proxy.User").starts_with("ANY(Proxy) /user/{tail:.*}"),
        "{}",
        row("Proxy.User")
    );
    assert!(
        row("Local.UserList").starts_with("GET     /user/list"),
        "{}",
        row("Local.UserList")
    );
    assert_eq!(table.len(), 7);

    // search / exist 看得见代理路由，并与请求分发一致。
    let hit = hirust_router::search("GET", "/user/a/b").expect("the proxy route");
    assert_eq!(hit.route.tag, "Proxy.User");
    assert_eq!(hit.params, vec![("tail".to_string(), "a/b".to_string())]);
    assert_eq!(
        hirust_router::search("GET", "/user/list")
            .expect("the local route")
            .route
            .tag,
        "Local.UserList"
    );
    assert!(
        hirust_router::search("POST", "/user/list").is_none(),
        "the local resource claims this path and answers 405"
    );
    assert_eq!(
        hirust_router::search("POST", "/x")
            .expect("the proxy route on the same path")
            .route
            .tag,
        "Proxy.X"
    );
    assert_eq!(
        hirust_router::search("GET", "/api/v1/q")
            .expect("the more specific proxy route")
            .route
            .tag,
        "Proxy.ApiV1"
    );
    assert!(hirust_router::exist("DELETE", "/api/anything/else"));
    assert!(!hirust_router::exist("GET", "/nope"));
}
