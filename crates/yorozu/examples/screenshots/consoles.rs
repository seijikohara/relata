//! Pictures of the consoles and of the graphs.

use yorozu::{
    model::drafts::Draft,
    ui::{
        console::View as ResultView,
        graph::{GraphView, Selection},
    },
};
use yorozu_core::Data;

use super::*;

const ORDERS: &str = "\
// The open orders of one customer
db.orders.find({ status: 'open', total: { $gt: 20 } })

db.orders.aggregate([
  { $group: { _id: '$status', orders: { $sum: 1 } } },
  { $sort: { orders: -1 } }
])
";
const PURCHASES: &str = "\
MATCH p = (c:Customer {name: \"Mina Sato\"})-[:BOUGHT]->(:Product)-[:IN_CATEGORY]->(:Category)
RETURN p
";
const KEYS: &str = "\
# The products with the most sales
ZRANGE ranking:products 0 2 WITHSCORES
GET page:home
HGETALL nothing
SET counter 1
";

impl Scene<'_> {
    /// Connects to all servers, opens a console with a text, and presses keys.
    fn console(&mut self, id: &'static str, text: &'static str, keys: &'static str) -> Result<()> {
        self.open_stores()?;
        self.open_console(id, text, keys)
    }

    pub fn open_console(
        &mut self,
        id: &'static str,
        text: &'static str,
        keys: &'static str,
    ) -> Result<()> {
        self.shell(|shell, window, cx| {
            shell.open_editor(Some(id.into()), None, window, cx);
            let console = shell.console().expect("the tab shows a console").clone();
            console.update(cx, |tab, cx| {
                let draft = Draft {
                    sql: text.into(),
                    ..tab.draft(cx)
                };
                tab.show(draft, window, cx);
            });
        })?;
        self.press(keys)
    }

    fn result_view(&mut self, view: ResultView) -> Result<()> {
        self.shell(|shell, window, cx| {
            let console = shell.console().expect("the tab shows a console").clone();
            console.update(cx, |tab, cx| tab.show_view(view, window, cx));
        })
    }

    pub fn console_documents(&mut self) -> Result<()> {
        self.console(CATALOG, ORDERS, "shift-cmd-enter cmd-up")
    }

    pub fn console_table(&mut self) -> Result<()> {
        self.console_documents()?;
        self.result_view(ResultView::Table)
    }

    pub fn console_messages(&mut self) -> Result<()> {
        self.console(SESSIONS, KEYS, "shift-cmd-enter")
    }

    pub fn console_problem(&mut self) -> Result<()> {
        self.console(CATALOG, "db.orders.find({ total: })", "cmd-enter")
    }

    pub fn console_danger(&mut self) -> Result<()> {
        self.console(CATALOG, "db.orders.deleteMany({})", "cmd-enter")
    }

    pub fn console_examples(&mut self) -> Result<()> {
        self.console(CATALOG, "", "cmd-up")
    }

    pub fn console_names(&mut self) -> Result<()> {
        self.console(CATALOG, "db.orders.", "cmd-down")?;
        self.write("f")
    }

    pub fn console_export(&mut self) -> Result<()> {
        self.console(CATALOG, ORDERS, "cmd-up cmd-down shift-cmd-enter")?;
        self.press("shift-cmd-e")
    }

    /// Shows the purchases of a customer, and selects a node.
    pub fn graph(&mut self) -> Result<()> {
        self.open_graph(PlaceKind::Label, "Customer")?;
        self.open_console(RECOMMENDATIONS, PURCHASES, "cmd-enter")?;
        let shell = self.shell.clone();
        self.update(|_, _| {})?;
        self.update(|_, cx| {
            let console = shell.read(cx).console().context("The tab has no console")?;
            let graph = console
                .read(cx)
                .graph()
                .context("The result has no graph")?;
            graph.clone().update(cx, |graph, cx| {
                graph.select(Some(Selection::Node(0)), cx);
            });
            anyhow::Ok(())
        })?
    }

    pub fn graph_elements(&mut self) -> Result<()> {
        self.console(RECOMMENDATIONS, PURCHASES, "cmd-enter")?;
        self.result_view(ResultView::Elements)
    }

    /// Shows every kind of line, nine labels, and a node outside the result.
    pub fn graph_lines(&mut self) -> Result<()> {
        let node = |id: &str, label: &str, name: &str| {
            Data::Node(Box::new(yorozu_core::Node {
                id: id.to_owned(),
                labels: vec![label.to_owned()],
                properties: vec![("name".to_owned(), Data::text(name))],
            }))
        };
        let step = |id: &str, kind: &str, start: &str, end: &str| {
            Data::Relationship(Box::new(yorozu_core::Relationship {
                id: id.to_owned(),
                kind: kind.to_owned(),
                start: start.to_owned(),
                end: end.to_owned(),
                properties: Vec::new(),
            }))
        };
        let labels = [
            "Customer", "Product", "Category", "Supplier", "City", "Order", "Review", "Campaign",
            "Employee",
        ];
        let mut values: Vec<Data> = labels
            .iter()
            .enumerate()
            .map(|(index, label)| node(&index.to_string(), label, &format!("{label} 京都 {index}")))
            .collect();
        for index in 1..labels.len() {
            let id = format!("a{index}");
            values.push(step(&id, "BELONGS_TO", &index.to_string(), "0"));
        }
        values.push(step("b", "BOUGHT", "0", "1"));
        values.push(step("c", "RETURNED", "0", "1"));
        values.push(step("d", "RECOMMENDS", "0", "0"));
        values.push(step("e", "RECOMMENDS_AGAIN", "0", "0"));
        values.push(step("f", "LIVES_IN", "3", "unknown"));
        let graph = yorozu::ui::graph::graph_of(&values).context("The values have no graph")?;
        self.update(|window, cx| {
            let view = cx.new(|cx| GraphView::new(graph, None, cx));
            gpui_kit::component::WindowExt::open_dialog(window, cx, move |dialog, _, _| {
                let picture = gpui_kit::ParentElement::child(
                    gpui_kit::Styled::h(gpui_kit::div(), px(620.)),
                    view.clone(),
                );
                gpui_kit::ParentElement::child(gpui_kit::Styled::w(dialog, px(1_000.)), picture)
            });
        })
    }
}
