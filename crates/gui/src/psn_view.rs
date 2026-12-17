//! Isolated official browser with a narrow rendered catalog and reviewed-batch bridge.
use anyhow::{Result, anyhow};
use eframe::egui;
use humble_redeemer_core::{
    psn::{OpenRequest, validate_cookies, validate_navigation},
    store::{data_root, private_dir},
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use wry::{
    Rect, WebContext, WebView, WebViewBuilder,
    dpi::{LogicalPosition, LogicalSize},
};
pub struct ManualView {
    view: Option<WebView>,
    _context: WebContext,
    directory: PathBuf,
    pub request: OpenRequest,
    loaded: Arc<AtomicBool>,
    events: std::sync::mpsc::Receiver<Value>,
    token: String,
    last_check: std::time::Instant,
    restore_pending: bool,
    fixture: bool,
}
impl ManualView {
    pub fn new(
        frame: &eframe::Frame,
        request: OpenRequest,
        cookies: Vec<Value>,
        demo: bool,
        fixture: bool,
    ) -> Result<Self> {
        let directory = data_root(demo)?
            .join("psn-private-view")
            .join(uuid_string());
        private_dir(&directory)?;
        let mut context = WebContext::new(Some(directory.clone()));
        let loaded = Arc::new(AtomicBool::new(false));
        let marker = loaded.clone();
        let (tx, events) = std::sync::mpsc::channel();
        let token = humble_redeemer_core::psn::claims::bridge_nonce();
        let script =
            include_str!("psn_bridge.js").replace("__HR_TOKEN__", &serde_json::to_string(&token)?);
        let mut builder = WebViewBuilder::new_with_web_context(&mut context)
            .with_initialization_script_for_main_only(script, false)
            .with_ipc_handler(move |request| {
                if request.body().len() <= 100_000
                    && (validate_navigation(&request.uri().to_string())
                        || (fixture && fixture_origin(&request.uri().to_string())))
                    && let Ok(value) = serde_json::from_str::<Value>(request.body())
                {
                    let _ = tx.send(value);
                }
            })
            .with_incognito(true)
            .with_devtools(false)
            .with_clipboard(true)
            .with_accept_first_mouse(true)
            .with_focused(true)
            .with_url("about:blank")
            .with_on_page_load_handler(move |event, url| {
                if matches!(event, wry::PageLoadEvent::Finished) && url != "about:blank" {
                    marker.store(true, Ordering::Relaxed);
                }
            })
            .with_navigation_handler(move |url| {
                url == "about:blank"
                    || (fixture && fixture_origin(&url))
                    || validate_navigation(&url)
            })
            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny);
        #[cfg(windows)]
        {
            use wry::WebViewBuilderExtWindows;
            builder = builder.with_additional_browser_args("");
        }
        if fixture {
            // Builder navigation applies Wry's custom-protocol URL mapping on
            // WebView2. A later load_url call does not perform that mapping.
            builder = builder
                .with_custom_protocol("hrpsnfixture".into(), |_, request| {
                    let html = if request.uri().path() == "/checkout" {
                        include_bytes!("psn_checkout_fixture.html").as_slice()
                    } else {
                        include_bytes!("psn_claim_fixture.html").as_slice()
                    };
                    wry::http::Response::builder()
                        .header("Content-Type", "text/html")
                        .body(std::borrow::Cow::Borrowed(html))
                        .expect("static fixture")
                })
                .with_url("hrpsnfixture://localhost/claim");
        }
        let view = builder.build_as_child(frame).map_err(|_| {
            anyhow!("The embedded PlayStation page could not open. Use Open in normal browser.")
        })?;
        validate_cookies(&cookies)?;
        let restore_pending = request.offer_id.is_empty() && !cookies.is_empty() && !fixture;
        for c in cookies {
            if c["expiry"]
                .as_i64()
                .is_some_and(|t| t <= humble_redeemer_core::model::now())
            {
                continue;
            }
            let (Some(name), Some(value), Some(domain)) = (
                c["name"].as_str(),
                c["value"].as_str(),
                c["domain"].as_str(),
            ) else {
                continue;
            };
            let mut cookie = wry::cookie::Cookie::build((name.to_owned(), value.to_owned()))
                .domain(domain.to_owned())
                .path(c["path"].as_str().unwrap_or("/").to_owned())
                .secure(c["secure"].as_bool().unwrap_or(true))
                .http_only(c["httpOnly"].as_bool().unwrap_or(true));
            if let Some(expiry) = c["expiry"]
                .as_i64()
                .and_then(|t| wry::cookie::time::OffsetDateTime::from_unix_timestamp(t).ok())
            {
                cookie = cookie.expires(expiry);
            }
            view.set_cookie(&cookie.build())?;
        }
        if !fixture {
            view.load_url(&request.url)?;
        }
        Ok(Self {
            view: Some(view),
            _context: context,
            directory,
            request,
            loaded,
            events,
            token,
            last_check: std::time::Instant::now(),
            restore_pending,
            fixture,
        })
    }
    pub fn park(&mut self) -> Result<()> {
        let view = self
            .view
            .as_ref()
            .ok_or_else(|| anyhow!("Browser closed"))?;
        view.set_visible(false)?;
        // Unload the document, retaining the isolated WebKit session in memory.
        view.load_url("about:blank")?;
        Ok(())
    }
    pub fn navigate(&mut self, request: OpenRequest) -> Result<()> {
        self.view
            .as_ref()
            .ok_or_else(|| anyhow!("Browser closed"))?
            .load_url(&request.url)?;
        while self.events.try_recv().is_ok() {}
        self.restore_pending = request.offer_id.is_empty() && !self.fixture;
        self.request = request;
        self.loaded.store(false, Ordering::Relaxed);
        Ok(())
    }
    pub fn bridge(&self, mode: &str, title: &str) -> Result<()> {
        let message = json!({"hrPsnToken":self.token,"mode":mode,"url":self.request.url,"title":title,"fixture":self.fixture});
        self.view
            .as_ref()
            .ok_or_else(|| anyhow!("Browser closed"))?
            .evaluate_script(&format!(
                "window.postMessage({}, '*');",
                serde_json::to_string(&message)?
            ))?;
        Ok(())
    }
    pub fn poll(&mut self, catalog: bool, active: bool) -> Option<Value> {
        let account = self.request.offer_id.is_empty() && !catalog;
        if (catalog || active || account)
            && self.last_check.elapsed() > std::time::Duration::from_secs(2)
        {
            let _ = self.bridge(
                if catalog {
                    "catalog"
                } else if account {
                    "account"
                } else {
                    "inspect"
                },
                "",
            );
            self.last_check = std::time::Instant::now();
        }
        let event = self.events.try_iter().last()?;
        if account && event["account_ready"] == true {
            self.restore_pending = false;
        } else if account && self.restore_pending && event["sign_in_visible"] == true {
            // Consume before navigation so a redirect back cannot loop.
            self.restore_pending = false;
            let _ = self.bridge("restore", "");
        }
        Some(event)
    }
    pub fn cookies(&self) -> Result<Vec<Value>> {
        let cookies=self.view.as_ref().ok_or_else(||anyhow!("Browser closed"))?.cookies()?.into_iter().filter(|c|c.domain().is_some_and(|d|humble_redeemer_core::psn::sony_host(d.trim_start_matches('.')))).map(|c|json!({"name":c.name(),"value":c.value(),"domain":c.domain(),"path":c.path().unwrap_or("/"),"secure":c.secure().unwrap_or(true),"httpOnly":c.http_only().unwrap_or(true),"expiry":c.expires_datetime().map(|d|d.unix_timestamp())})).collect();
        Ok(cookies)
    }
    pub fn loaded(&self) -> bool {
        self.loaded.load(Ordering::Relaxed)
    }
    pub fn layout(&self, rect: egui::Rect, visible: bool) {
        if let Some(view) = &self.view {
            let _ = view.set_visible(visible);
            if visible {
                let _ = view.set_bounds(Rect {
                    position: LogicalPosition::new(rect.min.x as f64, rect.min.y as f64).into(),
                    size: LogicalSize::new(rect.width() as f64, rect.height() as f64).into(),
                });
            }
        }
    }
}
fn fixture_origin(url: &str) -> bool {
    [
        "hrpsnfixture://localhost/claim",
        "http://hrpsnfixture.localhost/claim",
        "hrpsnfixture://localhost/checkout",
        "http://hrpsnfixture.localhost/checkout",
    ]
    .contains(&url)
}
fn uuid_string() -> String {
    format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    )
}
impl Drop for ManualView {
    fn drop(&mut self) {
        self.view.take();
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}
