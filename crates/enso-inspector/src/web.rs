//! The browser side (WebAssembly only): [`WebInspector`], the class the
//! webview's JavaScript creates.
//!
//! ```js
//! import init, { WebInspector } from "./enso_inspector.js";
//! await init();
//! const inspector = new WebInspector();
//! await inspector.start(canvas, (json) => vscode.postMessage(JSON.parse(json)));
//! window.addEventListener("message", (e) => inspector.receive(JSON.stringify(e.data)));
//! ```
//!
//! Messages are passed as JSON strings both ways: one format (the
//! protocol's), and no JavaScript object mapping to keep in sync.

use std::{cell::RefCell, rc::Rc};

use wasm_bindgen::prelude::*;

use crate::Inspector;

/// State shared between JavaScript calls and the eframe app (one thread
/// in the browser, so `Rc<RefCell>` is enough).
#[derive(Default)]
struct Shared {
    inbox: Vec<String>,
    ctx: Option<egui::Context>,
}

#[wasm_bindgen]
pub struct WebInspector {
    runner: eframe::WebRunner,
    shared: Rc<RefCell<Shared>>,
}

#[wasm_bindgen]
impl WebInspector {
    #[wasm_bindgen(constructor)]
    #[allow(clippy::new_without_default)] // JavaScript calls `new WebInspector()`
    pub fn new() -> Self {
        // Route `log` to the browser console (the webview's devtools).
        let _ = eframe::WebLogger::init(log::LevelFilter::Info);
        Self { runner: eframe::WebRunner::new(), shared: Rc::default() }
    }

    /// Start drawing into `canvas`. `post` is called with each JSON message
    /// for the extension. Returns a promise.
    pub fn start(&self, canvas: web_sys::HtmlCanvasElement, post: js_sys::Function) -> js_sys::Promise {
        let runner = self.runner.clone();
        let shared = self.shared.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let options = eframe::WebOptions { renderer: eframe::Renderer::Glow, ..Default::default() };
            runner
                .start(
                    canvas,
                    options,
                    Box::new(move |cc| {
                        shared.borrow_mut().ctx = Some(cc.egui_ctx.clone());
                        Ok(Box::new(App { inspector: Inspector::new(), shared, post }))
                    }),
                )
                .await?;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// A message from the extension (JSON). Handled at the next frame,
    /// which this requests.
    pub fn receive(&self, json: String) {
        let mut shared = self.shared.borrow_mut();
        shared.inbox.push(json);
        if let Some(ctx) = &shared.ctx {
            ctx.request_repaint();
        }
    }

    /// If the app panicked, why (for the webview to show).
    pub fn panic_message(&self) -> Option<String> {
        self.runner.panic_summary().map(|s| s.message())
    }
}

struct App {
    inspector: Inspector,
    shared: Rc<RefCell<Shared>>,
    post: js_sys::Function,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let inbox = std::mem::take(&mut self.shared.borrow_mut().inbox);
        for message in inbox {
            self.inspector.receive(&message);
        }
        self.inspector.ui(ui);
        for message in self.inspector.take_outgoing() {
            if let Err(err) = self.post.call1(&JsValue::NULL, &JsValue::from_str(&message)) {
                log::warn!("posting to the extension failed: {err:?}");
            }
        }
    }
}
