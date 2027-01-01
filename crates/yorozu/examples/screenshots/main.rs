//! Renders the window with invented databases and saves the images.
//!
//! The example uses the headless renderer of GPUI, so it needs no permission to
//! record the screen. The images contain no data of this Mac.
//!
//! ```sh
//! cargo run --package yorozu --example screenshots -- docs/images
//! ```
//!
//! A name after the folder renders only the scenes whose names contain it. With
//! `--all`, the example also renders the states that the documentation does not
//! show. With `--small`, it uses the smallest window and the largest text.

mod cassandra;
mod consoles;
mod demo;
mod documents;
mod dynamodb;
mod keys;
mod parts;
mod search;

use demo::stores::{
    ARCHIVE, ArchiveServer, CATALOG, DocumentServer, GraphServer, KeyServer, RECOMMENDATIONS,
    SEARCH, SESSIONS, SearchServer, TIMELINE, TimelineServer,
};

use std::{fs::File, io::BufWriter, path::Path, sync::Arc, time::Duration};

use anyhow::{Context as _, Result, ensure};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Context, Entity, HeadlessAppContext, Keystroke, Pixels, Size,
    Window, WindowAppearance, base::Root, px, size, test::TestWindowExt as _,
};
use image::{
    DynamicImage, RgbaImage,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use yorozu::{
    MIN_WINDOW_SIZE,
    actions::{self, About, ToggleInspector, ToggleProtection},
    assets::Assets,
    secrets::Memory,
    settings::{Settings, TEXT_SIZES, Values},
    store::Store,
    theme,
    ui::{
        Shell,
        table::{TableTab, View},
    },
};
use yorozu_core::{Backend, DataStore, Place, PlaceKind, TableName};

const WINDOW: Size<Pixels> = size(px(1_280.), px(800.));

/// The space and the text of the pictures.
struct Layout {
    window: Size<Pixels>,
    values: Values,
}

impl Layout {
    fn new(is_small: bool) -> Self {
        let mut values = Values::default();
        if is_small {
            values.text_size = TEXT_SIZES[TEXT_SIZES.len() - 1];
        }
        Self {
            window: if is_small { MIN_WINDOW_SIZE } else { WINDOW },
            values,
        }
    }
}

/// Changes the window before the picture.
type Act = fn(&mut Scene<'_>) -> Result<()>;

/// The time after which the app counts the rows that refer to a row.
const DELAY: Duration = Duration::from_secs(1);

/// A window with the connections.
struct Scene<'a> {
    cx: &'a mut HeadlessAppContext,
    window: AnyWindowHandle,
    shell: Entity<Shell>,
}

impl Scene<'_> {
    /// Changes the window with a function of its content.
    fn shell(
        &mut self,
        act: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>),
    ) -> Result<()> {
        let shell = self.shell.clone();
        self.update(|window, cx| shell.update(cx, |shell, cx| act(shell, window, cx)))
    }

    /// Connects to both shops.
    fn connect(&mut self) -> Result<()> {
        for id in ["staging", "production"] {
            self.shell(|shell, window, cx| shell.connect(&id.into(), window, cx))?;
        }
        Ok(())
    }

    /// Shows the servers without SQL as if the user connected to them, and opens a tab
    /// with a place of each one.
    fn open_stores(&mut self) -> Result<()> {
        let products = Place::new(PlaceKind::Collection, ["shop", "products"]);
        self.open_store(CATALOG, DocumentServer::new(), &products)?;
        let customers = Place::new(PlaceKind::Label, ["neo4j", "Customer"]);
        self.open_store(RECOMMENDATIONS, GraphServer::new(), &customers)?;
        let keys = Place::new(PlaceKind::KeySpace, ["0"]);
        self.open_store(SESSIONS, KeyServer::new(), &keys)
    }

    fn open_store(
        &mut self,
        id: &str,
        backend: impl Backend + 'static,
        place: &Place,
    ) -> Result<()> {
        let connections = self
            .cx
            .update(|cx| self.shell.read(cx).connections().clone());
        self.update(|_, cx| {
            connections.update(cx, |connections, cx| {
                let entry = connections.entry(id).context("The connection is missing")?;
                let profile = entry.saved.profile.clone();
                let store = DataStore::with_backend(profile, Box::new(backend))?;
                connections.show_store(id, store, cx);
                anyhow::Ok(())
            })
        })??;
        let id = id.to_owned().into();
        self.shell(|shell, window, cx| shell.open_place(&id, place, window, cx))
    }

    fn open(&mut self, connection: &str, table: &str) -> Result<()> {
        let table = TableName {
            schema: "main".to_owned(),
            name: table.to_owned(),
        };
        let id = connection.to_owned().into();
        self.shell(|shell, window, cx| shell.open_table(&id, &table, window, cx))
    }

    /// Changes the tab with a table.
    fn table(
        &mut self,
        act: impl FnOnce(&mut TableTab, &mut Window, &mut Context<TableTab>),
    ) -> Result<()> {
        let table = self.cx.update(|cx| self.shell.read(cx).table().cloned());
        let table = table.context("The tab shows no table")?;
        self.update(|window, cx| table.update(cx, |table, cx| act(table, window, cx)))
    }

    /// Selects a cell of the table.
    fn select(&mut self, row: usize, column: usize) -> Result<()> {
        self.table(|table, _, cx| {
            table
                .grid()
                .update(cx, |grid, cx| grid.select(row, column, cx));
        })
    }

    /// Opens an SQL editor, and presses the keys.
    fn sql(&mut self, connection: &str, sql: &'static str, keys: &'static str) -> Result<()> {
        self.connect()?;
        let id = connection.to_owned().into();
        self.shell(|shell, window, cx| shell.open_sql(Some(id), sql, window, cx))?;
        self.press(keys)
    }

    /// Goes from a customer to the orders, and to the lines of an order.
    fn follow_trail(&mut self) -> Result<()> {
        self.connect()?;
        self.open("production", "customers")?;
        self.select(41, 1)?;
        self.follow("orders")?;
        self.select(0, 0)?;
        self.follow("order_items")
    }

    /// Changes the lines of an order, but not in the database.
    fn change_lines(&mut self) -> Result<()> {
        self.follow_trail()?;
        self.select(3, 0)?;
        self.press("cmd-backspace")?;
        self.press("shift-cmd-n")?;
        self.write("6")?;
        self.press("tab")?;
        self.write("2")?;
        self.press("tab")?;
        self.write("18.00")?;
        self.press("enter")?;
        self.select(1, 3)?;
        self.press("enter")?;
        self.write("4")?;
        self.press("enter")
    }

    /// Changes a customer in the database after the user changed the same cell.
    fn collide(&mut self) -> Result<()> {
        self.connect()?;
        self.open("staging", "customers")?;
        self.select(6, 3)?;
        self.press("enter")?;
        self.write("Osaka")?;
        self.press("enter")?;
        let sql = "UPDATE customers SET city = 'Nara' WHERE id = 7";
        let id = "staging".into();
        self.shell(|shell, window, cx| shell.open_sql(Some(id), sql, window, cx))?;
        self.press("cmd-enter ctrl-tab cmd-s")?;
        self.click("apply-changes")
    }

    /// Compares the products of both shops.
    fn compare(&mut self) -> Result<()> {
        self.connect()?;
        self.open("staging", "products")?;
        self.press("shift-cmd-d cmd-enter")
    }

    /// Shows how a table receives a file.
    fn import(&mut self, content: &str) -> Result<()> {
        self.connect()?;
        self.open("staging", "products")?;
        let home = std::env::home_dir().context("The home folder has a path")?;
        let path = home.join("products.csv");
        std::fs::write(&path, content)?;
        self.table(|table, window, cx| table.import_file(path, window, cx))
    }

    fn click(&mut self, id: &'static str) -> Result<()> {
        self.update(|window, cx| window.click(id, cx))
    }

    fn follow(&mut self, table: &'static str) -> Result<()> {
        self.table(|tab, window, cx| tab.follow_referrer(table, window, cx))
    }

    /// Presses keys, such as `cmd-k`.
    fn press(&mut self, keys: &'static str) -> Result<()> {
        for key in keys.split_whitespace() {
            let key = Keystroke::parse(key)?;
            self.update(|window, cx| {
                window.dispatch_keystroke(key, cx);
            })?;
        }
        Ok(())
    }

    /// Types text into the field with the focus.
    fn write(&mut self, text: &'static str) -> Result<()> {
        self.update(|window, cx| window.input(text, cx))
    }

    fn update<R>(&mut self, act: impl FnOnce(&mut Window, &mut gpui_kit::App) -> R) -> Result<R> {
        let result = self.cx.update_window(self.window, |_, window, cx| {
            window.draw(cx).clear(cx);
            act(window, cx)
        })?;
        self.cx.run_until_parked();
        Ok(result)
    }
}

/// The pictures of the documentation.
const DOCUMENTED: &[(&str, Act)] = &[
    ("table", |scene| {
        scene.change_lines()?;
        // Without the row details, the window shows all columns.
        scene.update(|window, cx| window.dispatch_action(Box::new(ToggleInspector), cx))
    }),
    ("review", |scene| {
        scene.change_lines()?;
        scene.press("cmd-s")
    }),
    ("sql", |scene| {
        scene.sql("staging", REPORT, "cmd-up cmd-enter")
    }),
    ("compare", |scene| scene.compare()),
    ("documents", |scene| scene.documents_table()),
    ("graph", |scene| scene.graph()),
    ("keys", |scene| scene.keys_session()),
];

const REPORT: &str = "\
-- The customers with the highest turnover
SELECT c.id, c.name, c.city,
       count(*) AS orders,
       round(sum(o.total), 2) AS turnover
FROM customers AS c
JOIN orders AS o ON o.customer_id = c.id
WHERE o.status <> 'open'
GROUP BY c.id
ORDER BY turnover DESC
LIMIT 20;

SELECT name, price, stock FROM products WHERE stock < 20;
";

/// Other states that show problems of the layout.
const OTHER: &[(&str, Act)] = &[
    ("other-customers", |scene| {
        scene.connect()?;
        scene.open("production", "orders")?;
        scene.open("staging", "customers")?;
        scene.select(3, 4)
    }),
    ("other-view", |scene| {
        scene.connect()?;
        scene.open("staging", "open_orders")
    }),
    ("other-wrong-value", |scene| {
        scene.connect()?;
        scene.open("staging", "orders")?;
        scene.select(2, 5)?;
        scene.press("enter")?;
        scene.write("tomorrow")?;
        scene.press("enter")
    }),
    ("other-collision", |scene| scene.collide()),
    ("other-structure", |scene| {
        scene.connect()?;
        scene.open("staging", "orders")?;
        scene.table(|table, _, cx| table.show(View::Structure, cx))
    }),
    ("other-sql-danger", |scene| {
        scene.sql(
            "staging",
            "BEGIN;\nUPDATE orders SET status = 'paid' WHERE id = 1002;\nDELETE FROM search_terms;",
            "shift-cmd-enter",
        )
    }),
    ("other-sql-messages", |scene| {
        scene.sql(
            "staging",
            "BEGIN;\nUPDATE orders SET status = 'paid' WHERE id < 1020;\n\
             SELECT * FROM orders;\nSELECT id, nme FROM customers;",
            "shift-cmd-enter",
        )
    }),
    ("other-sql-refused", |scene| {
        let sql = "UPDATE orders SET status = 'paid' WHERE id = 1002";
        scene.sql("production", sql, "cmd-enter")
    }),
    ("other-sql-names", |scene| {
        scene.sql("staging", "SELECT * FROM orders AS o JOIN ", "cmd-down")?;
        scene.write("c")
    }),
    ("other-sql-plan", |scene| {
        scene.sql("staging", REPORT, "cmd-up alt-cmd-e")
    }),
    ("other-compare-structure", |scene| {
        scene.compare()?;
        let tab = scene
            .cx
            .update(|cx| scene.shell.read(cx).comparison().cloned());
        let tab = tab.context("The tab shows no comparison")?;
        scene.update(|_, cx| tab.update(cx, |tab, cx| tab.show_structure(cx)))
    }),
    ("other-compare-empty", |scene| {
        scene.sql("staging", "SELECT id, name FROM products", "shift-cmd-d")
    }),
    ("other-export", |scene| {
        scene.follow_trail()?;
        scene.press("shift-cmd-e")
    }),
    ("other-import", |scene| {
        scene.import(
            "Name,Price,Stock,Supplier\nPaper lantern,21.50,40,Kite Studio\n\
             Tea towel,9.00,120,Tidal Cafe\n",
        )
    }),
    ("other-import-problems", |scene| {
        scene.import("name;price;stock\nPaper lantern;21.50;many\nTea towel;cheap;12\n")
    }),
    ("other-history", |scene| {
        scene.sql("staging", REPORT, "shift-cmd-enter cmd-y")
    }),
    ("other-no-tab", |scene| scene.connect()),
    ("other-part-trees", |scene| scene.show_trees()),
    ("other-part-editors", |scene| scene.show_editors()),
    ("other-part-documents", |scene| {
        scene.show_document_changes()
    }),
    ("other-part-keys", |scene| scene.show_key_changes()),
    ("other-stores", |scene| scene.open_stores()),
    ("other-console-documents", |scene| scene.console_documents()),
    ("other-console-table", |scene| scene.console_table()),
    ("other-console-messages", |scene| scene.console_messages()),
    ("other-console-problem", |scene| scene.console_problem()),
    ("other-console-danger", |scene| scene.console_danger()),
    ("other-console-examples", |scene| scene.console_examples()),
    ("other-console-names", |scene| scene.console_names()),
    ("other-console-export", |scene| scene.console_export()),
    ("other-graph-node", |scene| scene.graph()),
    ("other-graph-elements", |scene| scene.graph_elements()),
    ("other-graph-lines", |scene| scene.graph_lines()),
    ("other-documents-table", |scene| scene.documents_table()),
    ("other-documents-changes", |scene| scene.documents_changes()),
    ("other-documents-review", |scene| scene.documents_review()),
    ("other-documents-text", |scene| scene.documents_text()),
    ("other-documents-problem", |scene| scene.documents_problem()),
    ("other-documents-wrong-value", |scene| {
        scene.documents_wrong_value()
    }),
    ("other-documents-structure", |scene| {
        scene.documents_structure()
    }),
    ("other-documents-empty", |scene| scene.documents_empty()),
    ("other-documents-menu", |scene| scene.documents_menu()),
    ("other-documents-nodes", |scene| scene.documents_nodes()),
    ("other-documents-relationship", |scene| {
        scene.documents_relationship()
    }),
    ("other-documents-export", |scene| scene.documents_export()),
    ("other-keys-hash", |scene| scene.keys_hash()),
    ("other-keys-session", |scene| scene.keys_session()),
    ("other-keys-tree", |scene| scene.keys_tree()),
    ("other-keys-changes", |scene| scene.keys_changes()),
    ("other-keys-review", |scene| scene.keys_review()),
    ("other-keys-document", |scene| scene.keys_document()),
    ("other-keys-document-text", |scene| {
        scene.keys_document_text()
    }),
    ("other-keys-text", |scene| scene.keys_text()),
    ("other-keys-text-editor", |scene| scene.keys_text_editor()),
    ("other-keys-bytes", |scene| scene.keys_bytes()),
    ("other-keys-stream", |scene| scene.keys_stream()),
    ("other-keys-unknown", |scene| scene.keys_unknown()),
    ("other-keys-problem", |scene| scene.keys_problem()),
    ("other-keys-new", |scene| scene.keys_new()),
    ("other-keys-expiry", |scene| scene.keys_expiry()),
    ("other-keys-group-deletion", |scene| {
        scene.keys_group_deletion()
    }),
    ("other-keys-password", |scene| scene.keys_password()),
    ("other-search-documents", |scene| scene.search_documents()),
    ("other-search-query", |scene| scene.search_query()),
    ("other-search-order", |scene| scene.search_order()),
    ("other-search-review", |scene| scene.search_review()),
    ("other-search-structure", |scene| scene.search_structure()),
    ("other-search-stream", |scene| scene.search_stream()),
    ("other-search-requests", |scene| scene.search_requests()),
    ("other-search-indexes", |scene| scene.search_indexes()),
    ("other-search-problem", |scene| scene.search_problem()),
    ("other-search-danger", |scene| scene.search_danger()),
    ("other-search-examples", |scene| scene.search_examples()),
    ("other-search-connection", |scene| scene.search_connection()),
    ("other-archive-items", |scene| scene.archive_items()),
    ("other-archive-index", |scene| scene.archive_index()),
    ("other-archive-review", |scene| scene.archive_review()),
    ("other-archive-structure", |scene| scene.archive_structure()),
    ("other-archive-console", |scene| {
        scene.archive_console_result()
    }),
    ("other-archive-problem", |scene| {
        scene.archive_console_problem()
    }),
    ("other-archive-examples", |scene| {
        scene.archive_console_examples()
    }),
    ("other-archive-connection", |scene| {
        scene.archive_connection()
    }),
    ("other-timeline-rows", |scene| scene.timeline_rows()),
    ("other-timeline-view", |scene| scene.timeline_view()),
    ("other-timeline-filtering", |scene| {
        scene.timeline_filtering()
    }),
    ("other-timeline-review", |scene| scene.timeline_review()),
    ("other-timeline-structure", |scene| {
        scene.timeline_structure()
    }),
    ("other-timeline-console", |scene| {
        scene.timeline_console_result()
    }),
    ("other-timeline-danger", |scene| {
        scene.timeline_console_danger()
    }),
    ("other-timeline-examples", |scene| {
        scene.timeline_console_examples()
    }),
    ("other-timeline-connection", |scene| {
        scene.timeline_connection()
    }),
    ("other-commands", |scene| {
        scene.connect()?;
        scene.press("cmd-k")
    }),
    ("other-connection", |scene| scene.press("cmd-n")),
    ("other-allow", |scene| {
        scene.connect()?;
        scene.open("production", "products")?;
        scene.update(|window, cx| window.dispatch_action(Box::new(ToggleProtection), cx))
    }),
    ("other-settings", |scene| scene.press("cmd-,")),
    ("other-settings-sql", |scene| {
        scene.press("cmd-, tab down enter")
    }),
    ("other-settings-appearance", |scene| {
        scene.press("cmd-, tab down down enter")
    }),
    ("other-about", |scene| {
        scene.update(|window, cx| window.dispatch_action(Box::new(About), cx))
    }),
    ("other-large-text", |scene| {
        scene.follow_trail()?;
        scene.press("cmd-= cmd-= cmd-=")
    }),
];

fn main() -> Result<()> {
    let mut arguments = std::env::args().skip(1);
    let folder = arguments.next().context("Pass the folder for the images")?;
    let arguments: Vec<String> = arguments.collect();
    let (options, names): (Vec<_>, Vec<_>) = arguments
        .into_iter()
        .partition(|argument| argument.starts_with("--"));
    let has_all = options.iter().any(|option| option == "--all");

    let layout = Layout::new(options.iter().any(|option| option == "--small"));

    let home = tempfile::tempdir()?;
    let home = home.path().canonicalize()?;
    // SAFETY: the program has no other threads yet.
    unsafe { std::env::set_var("HOME", &home) };
    let store = demo::create(&home)?;
    let other = if has_all || !names.is_empty() {
        OTHER
    } else {
        &[]
    };
    let mut count = 0;
    for (name, act) in DOCUMENTED.iter().chain(other) {
        if !names.is_empty() && !names.iter().any(|part| name.contains(part.as_str())) {
            continue;
        }
        for (suffix, appearance) in [
            ("light", WindowAppearance::Light),
            ("dark", WindowAppearance::Dark),
        ] {
            let name = format!("{name}-{suffix}");
            // Each picture starts without the texts of the previous one.
            for file in ["editors.json", "history.json"] {
                store.write(file, &[(); 0])?;
            }
            let image = render(store.clone(), appearance, &layout, *act)
                .with_context(|| format!("Failed to render {name}"))?;
            save(Path::new(&folder), &name, image)?;
            count += 1;
        }
    }
    if has_all {
        let image = render(Store::temporary(), WindowAppearance::Light, &layout, |_| {
            Ok(())
        })?;
        save(Path::new(&folder), "other-welcome-light", image)?;
    }
    ensure!(count > 0, "No scene has this name");
    Ok(())
}

/// Opens the window, performs the steps, and returns the image.
fn render(
    store: Store,
    appearance: WindowAppearance,
    layout: &Layout,
    act: Act,
) -> Result<RgbaImage> {
    let text_system = gpui_kit::platform::current_platform(true).text_system();
    let mut cx = HeadlessAppContext::with_platform(text_system, Arc::new(Assets), || {
        gpui_kit::platform::current_headless_renderer()
    });
    // The window waits for the real threads of the databases.
    cx.allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::init(cx);
        Settings::temporary(layout.values.clone(), cx);
        actions::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut shell = None;
    let window = cx.open_window(layout.window, |window, cx| {
        let view = cx.new(|cx| Shell::new(store, Arc::new(Memory::default()), window, cx));
        shell = Some(view.clone());
        cx.new(|cx| Root::new(view, window, cx))
    })?;
    cx.run_until_parked();
    // GPUI announces the appearance of a new window, which selects the theme.
    cx.update(|cx| theme::apply(appearance, cx));
    let mut scene = Scene {
        cx: &mut cx,
        window: window.into(),
        shell: shell.context("The window has a content")?,
    };
    act(&mut scene)?;
    scene.cx.advance_clock(DELAY);
    // A part of the layout needs the size from the previous drawing.
    for _ in 0..3 {
        scene.update(|_, _| {})?;
    }
    cx.capture_screenshot(window.into())
}

fn save(folder: &Path, name: &str, image: RgbaImage) -> Result<()> {
    let path = folder.join(format!("{name}.png"));
    let file = BufWriter::new(File::create(&path)?);
    // The window is opaque, so the image needs no transparency.
    let image = DynamicImage::from(DynamicImage::from(image).into_rgb8());
    image.write_with_encoder(PngEncoder::new_with_quality(
        file,
        CompressionType::Best,
        FilterType::Adaptive,
    ))?;
    println!("{}", path.display());
    Ok(())
}
