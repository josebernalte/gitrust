//! Database connections and their live PostgreSQL catalog.

use std::time::Duration;

use eframe::egui::{self, RichText};
use gitrust_core::DatabaseConnection;
use postgres::{Config, NoTls, SimpleQueryMessage};

use crate::theme;

pub struct Panel {
    adding: bool,
    kind: String,
    host: String,
    port: String,
    user: String,
    password: String,
    database: String,
    name: String,
    save_password: bool,
    error: Option<String>,
    catalogs: Vec<Catalog>,
}

#[derive(Clone)]
pub struct Request {
    pub connection: DatabaseConnection,
    password: String,
}

#[derive(Clone)]
pub struct Catalog {
    pub connection: DatabaseConnection,
    pub databases: Vec<CatalogDatabase>,
    password: String,
}

#[derive(Clone)]
pub struct CatalogDatabase {
    name: String,
    tables: Vec<String>,
    views: Vec<String>,
    error: Option<String>,
}

pub enum Act {
    Connect { request: Request, save: bool },
    Edit(DatabaseConnection),
    Delete(String),
    OpenTable(Catalog, String, String),
}

/// The central SQL editor for one live connection.
pub struct Workspace {
    catalog: Catalog,
    pub sql: String,
    pub split: f32,
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
    selected: Vec<bool>,
    original: Vec<Vec<String>>,
    row_ids: Vec<Vec<String>>,
    key_columns: Vec<String>,
    target: Option<String>,
    column_widths: Vec<f32>,
    page: usize,
    page_size: usize,
    total: Option<i64>,
    schema_form: Option<SchemaForm>,
    status: String,
}

struct SchemaField { name: String, kind: String, length: String, not_null: bool, primary: bool, default: String }
struct SchemaForm { table: String, fields: Vec<SchemaField>, editing: bool, tab: usize, note: String }

impl Workspace {
    pub fn table(catalog: Catalog, database: String, table: String) -> Self {
        let quoted = table.split('.').map(|part| format!("\"{}\"", part.replace('"', "\"\""))).collect::<Vec<_>>().join(".");
        let mut catalog = catalog;
        // The catalog is initially read through `postgres` when no database
        // was specified. Tables must be queried through the database that
        // owns their schema instead.
        catalog.connection.database = database.clone();
        let key_columns = primary_key(&catalog, &table);
        let order = if key_columns.is_empty() { String::new() } else { format!("\nORDER BY {}", key_columns.iter().map(|column| format!("{} ASC", quote_identifier(column))).collect::<Vec<_>>().join(", ")) };
        let key_note = if key_columns.is_empty() { " · sin clave primaria".to_string() } else { String::new() };
        let mut workspace = Self { catalog, sql: format!("SELECT *\nFROM {table}{order};"), split: 0.48, columns: Vec::new(), rows: Vec::new(), selected: Vec::new(), original: Vec::new(), row_ids: Vec::new(), key_columns, target: Some(quoted), column_widths: Vec::new(), page: 0, page_size: 200, total: None, schema_form: None, status: format!("{database}.{table}{key_note}"), };
        execute(&mut workspace, false);
        workspace
    }
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            adding: false,
            kind: "PostgreSQL".to_string(),
            host: "localhost".to_string(),
            port: "5432".to_string(),
            user: String::new(),
            password: String::new(),
            database: String::new(),
            name: String::new(),
            save_password: false,
            error: None,
            catalogs: Vec::new(),
        }
    }
}

impl Panel {
    pub fn connected(&mut self, catalog: Catalog) {
        self.catalogs
            .retain(|known| known.connection.name != catalog.connection.name);
        self.catalogs.insert(0, catalog);
        self.adding = false;
        self.password.clear();
        self.error = None;
    }

    pub fn failed(&mut self, error: String) {
        self.error = Some(error);
    }

    pub fn edit(&mut self, connection: DatabaseConnection) {
        self.adding = true;
        self.kind = connection.kind;
        self.host = connection.host;
        self.port = connection.port.to_string();
        self.user = connection.user;
        self.database = connection.database;
        self.name = connection.name;
        self.password.clear();
        self.error = None;
    }

    pub fn forget(&mut self, name: &str) {
        self.catalogs.retain(|catalog| catalog.connection.name != name);
    }
}

/// Opens a PostgreSQL connection and reads the databases visible to its role.
/// Passwords travel only in this request and are never persisted.
pub fn connect(request: &Request) -> Result<Catalog, String> {
    if request.connection.kind != "PostgreSQL" {
        return Err(format!(
            "{} aún no tiene un controlador integrado",
            request.connection.kind
        ));
    }
    let mut client = client_for(request, if request.connection.database.is_empty() { "postgres" } else { &request.connection.database })?;
    let rows = client
        .query(
            "SELECT datname FROM pg_database WHERE datistemplate = false ORDER BY datname",
            &[],
        )
        .map_err(|err| format!("Conectado, pero no se pudo leer el catálogo: {err}"))?;
    let databases = rows.into_iter().map(|row| row.get::<_, String>(0)).map(|name| {
        let result = client_for(request, &name).and_then(|mut database| {
            let tables = database.query("SELECT table_schema || '.' || table_name FROM information_schema.tables WHERE table_type = 'BASE TABLE' AND table_schema NOT IN ('pg_catalog', 'information_schema') ORDER BY 1 LIMIT 200", &[])
                .map_err(|err| err.to_string())?.into_iter().map(|row| row.get::<_, String>(0)).collect();
            let views = database.query("SELECT table_schema || '.' || table_name FROM information_schema.views WHERE table_schema NOT IN ('pg_catalog', 'information_schema') ORDER BY 1 LIMIT 200", &[])
                .map_err(|err| err.to_string())?.into_iter().map(|row| row.get::<_, String>(0)).collect();
            Ok((tables, views))
        });
        match result {
            Ok((tables, views)) => CatalogDatabase { name, tables, views, error: None },
            Err(error) => CatalogDatabase { name, tables: Vec::new(), views: Vec::new(), error: Some(error) },
        }
    }).collect();
    Ok(Catalog { connection: request.connection.clone(), databases, password: request.password.clone() })
}

fn client_for(request: &Request, database: &str) -> Result<postgres::Client, String> {
    let mut config = Config::new();
    config.host(&request.connection.host).port(request.connection.port).user(&request.connection.user).dbname(database).connect_timeout(Duration::from_secs(5));
    if !request.password.is_empty() { config.password(&request.password); }
    config.connect(NoTls).map_err(|err| format!("No se pudo conectar a {database}: {err}"))
}

fn client_for_catalog(catalog: &Catalog) -> Result<postgres::Client, String> {
    client_for(&Request { connection: catalog.connection.clone(), password: catalog.password.clone() }, if catalog.connection.database.is_empty() { "postgres" } else { &catalog.connection.database })
}

fn primary_key(catalog: &Catalog, table: &str) -> Vec<String> {
    let Ok(mut client) = client_for_catalog(catalog) else { return Vec::new(); };
    client.query(
        "SELECT attribute.attname FROM pg_index index JOIN pg_attribute attribute ON attribute.attrelid = index.indrelid AND attribute.attnum = ANY(index.indkey) WHERE index.indrelid = to_regclass($1) AND index.indisprimary ORDER BY array_position(index.indkey, attribute.attnum)",
        &[&table],
    ).map(|rows| rows.into_iter().map(|row| row.get::<_, String>(0)).collect()).unwrap_or_default()
}

fn temporal_columns(catalog: &Catalog, table: &str) -> Vec<String> {
    let Some((schema, name)) = table.rsplit_once('.') else { return Vec::new(); };
    let Ok(mut client) = client_for_catalog(catalog) else { return Vec::new(); };
    client.query("SELECT column_name FROM information_schema.columns WHERE table_schema = $1 AND table_name = $2 AND data_type IN ('date', 'timestamp without time zone', 'timestamp with time zone', 'time without time zone', 'time with time zone')", &[&schema, &name])
        .map(|rows| rows.into_iter().map(|row| row.get::<_, String>(0)).collect())
        .unwrap_or_default()
}

pub fn show(
    ui: &mut egui::Ui,
    panel: &mut Panel,
    saved: &[DatabaseConnection],
) -> Option<Act> {
    let mut act = None;
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("DATABASE")
                .font(theme::medium(11.5))
                .color(theme::muted()),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if connection_icon_button(ui, ConnectionIcon::Add)
                .on_hover_text("Nueva conexión")
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                panel.adding = true;
                panel.error = None;
            }
        });
    });
    ui.add_space(6.0);
    if panel.adding {
        form(ui, panel, &mut act);
    } else if panel.catalogs.is_empty() && saved.is_empty() {
        theme::empty(ui, "Crea una conexión para explorar tus bases de datos");
    } else {
        egui::ScrollArea::vertical()
            .id_salt("database-tree")
            .show(ui, |ui| {
                for catalog in &panel.catalogs {
                    connection_tree(ui, catalog, &mut act);
                }
                for connection in saved.iter().filter(|saved| {
                    !panel
                        .catalogs
                        .iter()
                        .any(|live| live.connection.name == saved.name)
                }) {
                    saved_connection(ui, connection, &mut act);
                }
            });
    }
    act
}

fn form(ui: &mut egui::Ui, panel: &mut Panel, act: &mut Option<Act>) {
    ui.label(
        RichText::new("NUEVA CONEXIÓN")
            .font(theme::strong(13.0))
            .color(theme::text()),
    );
    ui.add_space(6.0);
    field(ui, "TIPO DE BASE DE DATOS *", |ui| {
        egui::ComboBox::from_id_salt("database-kind")
            .selected_text(&panel.kind)
            .show_ui(ui, |ui| {
                for kind in ["PostgreSQL", "MySQL", "SQLite", "SQL Server"] {
                    ui.selectable_value(&mut panel.kind, kind.to_string(), kind);
                }
            });
    });
    field(ui, "HOST / SERVIDOR *", |ui| {
        ui.add(egui::TextEdit::singleline(&mut panel.host).desired_width(f32::INFINITY));
    });
    field(ui, "PUERTO *", |ui| {
        ui.add(egui::TextEdit::singleline(&mut panel.port).desired_width(f32::INFINITY));
    });
    field(ui, "USUARIO *", |ui| {
        ui.add(egui::TextEdit::singleline(&mut panel.user).desired_width(f32::INFINITY));
    });
    field(ui, "CONTRASEÑA", |ui| {
        ui.add(
            egui::TextEdit::singleline(&mut panel.password)
                .password(true)
                .desired_width(f32::INFINITY),
        );
    });
    ui.checkbox(
        &mut panel.save_password,
        "Guardar contraseña en el llavero del sistema",
    )
    .on_hover_text("La integración con el llavero se añadirá junto a los demás controladores");
    field(ui, "BASE DE DATOS", |ui| {
        ui.add(egui::TextEdit::singleline(&mut panel.database).desired_width(f32::INFINITY));
    });
    ui.label(
        RichText::new("Déjala vacía para listar todas las bases visibles en el servidor.")
            .font(theme::body(10.5))
            .color(theme::faint()),
    );
    field(ui, "NOMBRE DE CONEXIÓN *", |ui| {
        ui.add(egui::TextEdit::singleline(&mut panel.name).desired_width(f32::INFINITY));
    });
    if let Some(error) = &panel.error {
        ui.label(
            RichText::new(error)
                .color(theme::removed())
                .font(theme::body(11.5)),
        );
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui.button("Cancelar").clicked() {
            panel.adding = false;
        }
        let test = ui.button("Probar conexión").clicked();
        let save = ui.button("Guardar y conectar").clicked();
        if test || save {
            match request(panel) {
                Ok(request) => *act = Some(Act::Connect { request, save }),
                Err(error) => panel.error = Some(error),
            }
        }
    });
}

fn request(panel: &Panel) -> Result<Request, String> {
    if panel.host.trim().is_empty() || panel.user.trim().is_empty() || panel.name.trim().is_empty() {
        return Err("Completa los campos obligatorios".to_string());
    }
    let port = panel
        .port
        .trim()
        .parse()
        .map_err(|_| "El puerto debe ser un número válido".to_string())?;
    Ok(Request {
        connection: DatabaseConnection {
            name: panel.name.trim().to_string(),
            kind: panel.kind.clone(),
            host: panel.host.trim().to_string(),
            port,
            user: panel.user.trim().to_string(),
            database: panel.database.trim().to_string(),
        },
        password: panel.password.clone(),
    })
}

fn field(ui: &mut egui::Ui, label: &str, body: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(3.0);
    ui.label(
        RichText::new(label)
            .font(theme::medium(10.5))
            .color(theme::muted()),
    );
    body(ui);
}

fn connection_tree(ui: &mut egui::Ui, catalog: &Catalog, act: &mut Option<Act>) {
    let connection = &catalog.connection;
    let id = ui.make_persistent_id(("database-connection", &connection.name));
    let state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);
    state.show_header(ui, |ui| {
        connection_header(ui, connection, act);
    }).body(|ui| {
        ui.label(
            RichText::new(format!(
                "{}:{} · {}",
                connection.host, connection.port, connection.user
            ))
            .font(theme::body(11.0))
            .color(theme::muted()),
        );
        for database in &catalog.databases {
            egui::CollapsingHeader::new(RichText::new(&database.name).font(theme::medium(12.0)))
                .id_salt(id.with(&database.name))
                .show(ui, |ui| {
                    if let Some(error) = &database.error {
                        ui.label(RichText::new(format!("No se pudo abrir: {error}")).font(theme::body(10.5)).color(theme::removed()));
                    } else {
                        objects(ui, "Tables", &database.tables, id.with((&database.name, "tables")), Some((catalog, &database.name)), act);
                        objects(ui, "Views", &database.views, id.with((&database.name, "views")), None, act);
                    }
                });
        }
    });
}

fn objects(ui: &mut egui::Ui, label: &str, entries: &[String], id: egui::Id, table_source: Option<(&Catalog, &str)>, act: &mut Option<Act>) {
    egui::CollapsingHeader::new(RichText::new(format!("{label} ({})", entries.len())).font(theme::body(11.5))).id_salt(id).show(ui, |ui| {
        if entries.is_empty() { ui.label(RichText::new("Sin elementos").font(theme::body(10.5)).color(theme::faint())); }
        for entry in entries {
            match table_source {
                Some((catalog, database)) if ui.selectable_label(false, RichText::new(entry).font(theme::mono(11.0)).color(theme::text())).clicked() => {
                    *act = Some(Act::OpenTable(catalog.clone(), database.to_string(), entry.clone()));
                }
                Some(_) => {}
                None => { ui.label(RichText::new(entry).font(theme::mono(11.0)).color(theme::text())); }
            }
        }
    });
}

/// Draws the resizable SQL editor and its latest result set. It uses
/// PostgreSQL's simple-query protocol, so any ordinary SELECT, INSERT, UPDATE,
/// DELETE or DDL statement can be submitted as written.
pub fn workspace(ui: &mut egui::Ui, workspace: &mut Workspace) {
    let available = ui.available_rect_before_wrap();
    let min_top = 120.0;
    let min_bottom = 130.0;
    let top = (available.height() * workspace.split).clamp(min_top, (available.height() - min_bottom).max(min_top));
    ui.allocate_ui_with_layout(egui::vec2(available.width(), top), egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("SQL").font(theme::strong(13.0)));
            if ui.button("▶ Ejecutar").clicked() { execute(workspace, true); }
            ui.menu_button("Esquema", |ui| {
                if ui.button("Crear base de datos").clicked() { workspace.sql = "CREATE DATABASE nueva_base;".to_string(); ui.close_menu(); }
                if ui.button("Eliminar base de datos").clicked() { workspace.sql = "DROP DATABASE nombre_base;".to_string(); ui.close_menu(); }
                if ui.button("Crear tabla").clicked() { workspace.sql = "CREATE TABLE public.nueva_tabla (\n  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY\n);".to_string(); ui.close_menu(); }
                if ui.button("Modificar tabla / campos").clicked() { workspace.sql = "ALTER TABLE public.nombre_tabla\n  ADD COLUMN nuevo_campo text;".to_string(); ui.close_menu(); }
                if ui.button("Eliminar tabla").clicked() { workspace.sql = "DROP TABLE public.nombre_tabla;".to_string(); ui.close_menu(); }
                if ui.button("Crear o actualizar vista").clicked() { workspace.sql = "CREATE OR REPLACE VIEW public.nueva_vista AS\nSELECT * FROM public.nombre_tabla;".to_string(); ui.close_menu(); }
                if ui.button("Eliminar vista").clicked() { workspace.sql = "DROP VIEW public.nombre_vista;".to_string(); ui.close_menu(); }
            });
            if ui.button("＋ Añadir fila").clicked() && !workspace.columns.is_empty() {
                workspace.rows.push(vec![String::new(); workspace.columns.len()]);
                workspace.selected.push(false);
                workspace.original.push(Vec::new());
                workspace.row_ids.push(Vec::new());
            }
            if ui.button("Persistir cambios").clicked() { persist(workspace); }
        });
        ui.add(egui::TextEdit::multiline(&mut workspace.sql).desired_width(f32::INFINITY).desired_rows(8).font(theme::mono(12.0)));
    });
    let (divider, response) = ui.allocate_exact_size(egui::vec2(available.width(), 7.0), egui::Sense::drag());
    ui.painter().hline(divider.x_range(), divider.center().y, egui::Stroke::new(1.0, theme::edge()));
    if response.dragged() { workspace.split = ((top + response.drag_delta().y) / available.height()).clamp(0.2, 0.8); }
    ui.allocate_ui_with_layout(egui::vec2(available.width(), ui.available_height()), egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("RESULTADOS").font(theme::strong(12.0)));
            ui.label(RichText::new(&workspace.status).font(theme::body(11.0)).color(theme::muted()));
            if let Some(total) = workspace.total {
                let pages = ((total.max(1) as usize - 1) / workspace.page_size) + 1;
                if ui.add_enabled(workspace.page > 0, egui::Button::new("‹")).clicked() { workspace.page -= 1; execute(workspace, false); }
                ui.label(RichText::new(format!("Página {} / {} · {total} filas", workspace.page + 1, pages)).font(theme::body(11.0)).color(theme::muted()));
                if ui.add_enabled((workspace.page + 1) * workspace.page_size < total as usize, egui::Button::new("›")).clicked() { workspace.page += 1; execute(workspace, false); }
            }
            if ui.button("Borrar filas marcadas").clicked() { delete_marked(workspace); }
        });
        egui::ScrollArea::both().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add_sized(egui::vec2(22.0, 20.0), egui::Label::new(""));
                for index in 0..workspace.columns.len() {
                    let width = workspace.column_widths.get(index).copied().unwrap_or(150.0);
                    ui.add_sized(egui::vec2(width, 20.0), egui::Label::new(RichText::new(&workspace.columns[index]).font(theme::medium(11.5))));
                    let (divider, response) = ui.allocate_exact_size(egui::vec2(5.0, 20.0), egui::Sense::drag());
                    ui.painter().vline(divider.center().x, divider.y_range(), egui::Stroke::new(1.0, theme::edge()));
                    if response.dragged() { workspace.column_widths[index] = (width + response.drag_delta().x).max(70.0); }
                }
            });
            for (row_index, row) in workspace.rows.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut workspace.selected[row_index], "");
                    for (column, cell) in row.iter_mut().enumerate() {
                        let width = workspace.column_widths.get(column).copied().unwrap_or(150.0);
                        ui.add_sized(egui::vec2(width, 22.0), egui::TextEdit::singleline(cell).font(theme::mono(11.0)));
                        ui.add_space(5.0);
                    }
                });
            }
        });
    });
}

fn execute(workspace: &mut Workspace, reset_page: bool) {
    if reset_page { workspace.page = 0; }
    let raw_sql = workspace.sql.trim().trim_end_matches(';').trim();
    let paged = raw_sql.to_ascii_lowercase().starts_with("select") && !raw_sql.to_ascii_lowercase().contains(" limit ");
    let sql = if paged { format!("{raw_sql} LIMIT {} OFFSET {}", workspace.page_size, workspace.page * workspace.page_size) } else { workspace.sql.clone() };
    match client_for_catalog(&workspace.catalog).and_then(|mut client| {
        let total = if paged { client.query_one(&format!("SELECT COUNT(*) FROM ({raw_sql}) AS gitrust_count"), &[]).ok().map(|row| row.get::<_, i64>(0)) } else { None };
        let messages = client.simple_query(&sql).map_err(|error| error.to_string())?;
        Ok((messages, total))
    }) {
        Ok((messages, total)) => {
            let mut columns = Vec::new(); let mut rows: Vec<Vec<String>> = Vec::new(); let mut status = "Consulta ejecutada".to_string();
            for message in messages {
                match message {
                    SimpleQueryMessage::RowDescription(description) => columns = description.iter().map(|column| column.name().to_string()).collect(),
                    SimpleQueryMessage::Row(row) => rows.push((0..row.len()).map(|index| row.get(index).unwrap_or("NULL").to_string()).collect()),
                    SimpleQueryMessage::CommandComplete(count) => status = format!("Consulta ejecutada · {count} filas afectadas"),
                    _ => {}
                }
            }
            let key_positions = workspace.key_columns.iter().filter_map(|key| columns.iter().position(|column| column == key)).collect::<Vec<_>>();
            let row_ids = if key_positions.len() == workspace.key_columns.len() { rows.iter().map(|row| key_positions.iter().filter_map(|index| row.get(*index).cloned()).collect()).collect() } else { vec![Vec::new(); rows.len()] };
            if workspace.column_widths.len() != columns.len() { workspace.column_widths = vec![150.0; columns.len()]; }
            if let Some(total) = total { status = format!("{status} · mostrando {}–{} de {total}", workspace.page * workspace.page_size + 1, workspace.page * workspace.page_size + rows.len()); }
            workspace.total = total; workspace.columns = columns; workspace.selected = vec![false; rows.len()]; workspace.original = rows.clone(); workspace.rows = rows; workspace.row_ids = row_ids; workspace.status = status;
        }
        Err(error) => workspace.status = format!("Error SQL: {error}"),
    }
}

fn persist(workspace: &mut Workspace) {
    let Some(target) = &workspace.target else { workspace.status = "Selecciona una tabla para persistir cambios de cuadrícula.".to_string(); return; };
    if workspace.key_columns.is_empty() && workspace.rows.iter().any(|row| !row.is_empty()) {
        workspace.status = "Esta tabla no tiene clave primaria; no es seguro persistir cambios desde la cuadrícula.".to_string();
        return;
    }
    let mut statements = Vec::new();
    for index in 0..workspace.rows.len() {
        if workspace.row_ids[index].is_empty() {
            let pairs = workspace.columns.iter().zip(&workspace.rows[index]).filter(|(column, value)| !(column.as_str() == "id" && value.is_empty())).collect::<Vec<_>>();
            let columns = pairs.iter().map(|(column, _)| quote_identifier(column)).collect::<Vec<_>>().join(", ");
            let values = pairs.iter().map(|(_, value)| quote_literal(value)).collect::<Vec<_>>().join(", ");
            statements.push(format!("INSERT INTO {target} ({columns}) VALUES ({values})"));
        } else if workspace.rows[index] != workspace.original[index] {
            let assignments = workspace.columns.iter().zip(&workspace.rows[index]).map(|(column, value)| format!("{} = {}", quote_identifier(column), quote_literal(value))).collect::<Vec<_>>().join(", ");
            let condition = key_condition(&workspace.key_columns, &workspace.row_ids[index]);
            statements.push(format!("UPDATE {target} SET {assignments} WHERE {condition}"));
        }
    }
    if statements.is_empty() { workspace.status = "No hay cambios que persistir.".to_string(); return; }
    match client_for_catalog(&workspace.catalog).and_then(|mut client| client.batch_execute(&statements.join("; ")).map_err(|error| error.to_string())) {
        Ok(()) => { workspace.status = "Cambios persistidos.".to_string(); execute(workspace, false); }
        Err(error) => workspace.status = format!("No se pudieron persistir los cambios: {error}"),
    }
}

fn delete_marked(workspace: &mut Workspace) {
    let Some(target) = &workspace.target else { workspace.status = "Selecciona una tabla para borrar filas.".to_string(); return; };
    if workspace.key_columns.is_empty() { workspace.status = "Esta tabla no tiene clave primaria; no es seguro borrar filas desde la cuadrícula.".to_string(); return; }
    let conditions = workspace.selected.iter().enumerate().filter(|(_, selected)| **selected).filter_map(|(index, _)| (!workspace.row_ids[index].is_empty()).then(|| key_condition(&workspace.key_columns, &workspace.row_ids[index]))).collect::<Vec<_>>();
    if conditions.is_empty() { workspace.status = "Marca al menos una fila guardada para eliminarla.".to_string(); return; }
    let sql = format!("DELETE FROM {target} WHERE {}", conditions.into_iter().map(|condition| format!("({condition})")).collect::<Vec<_>>().join(" OR "));
    match client_for_catalog(&workspace.catalog).and_then(|mut client| client.batch_execute(&sql).map_err(|error| error.to_string())) {
        Ok(()) => { workspace.status = "Filas eliminadas.".to_string(); execute(workspace, false); }
        Err(error) => workspace.status = format!("No se pudieron borrar las filas: {error}"),
    }
}

fn quote_identifier(value: &str) -> String { format!("\"{}\"", value.replace('"', "\"\"")) }
fn quote_literal(value: &str) -> String { format!("'{}'", value.replace('\'', "''")) }
fn key_condition(columns: &[String], values: &[String]) -> String { columns.iter().zip(values).map(|(column, value)| format!("{} = {}", quote_identifier(column), quote_literal(value))).collect::<Vec<_>>().join(" AND ") }

fn saved_connection(ui: &mut egui::Ui, connection: &DatabaseConnection, act: &mut Option<Act>) {
    let id = ui.make_persistent_id(("saved-database-connection", &connection.name));
    let state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);
    let response = state.show_header(ui, |ui| {
        connection_header(ui, connection, act)
    }).body(|ui| {
        ui.label(
            RichText::new("Reconecta para consultar las bases disponibles.")
                .font(theme::body(11.0))
                .color(theme::faint()),
        );
    });
    let label = response.1.inner;
    if label.clicked() {
        *act = Some(Act::Connect {
            request: Request {
                connection: connection.clone(),
                password: String::new(),
            },
            save: false,
        });
    }
    if label.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
}

fn connection_header(ui: &mut egui::Ui, connection: &DatabaseConnection, act: &mut Option<Act>) -> egui::Response {
    ui.horizontal(|ui| {
        let hovered = ui.rect_contains_pointer(ui.available_rect_before_wrap());
        database_icon(ui);
        let label = ui.add(
            egui::Label::new(RichText::new(format!("{}  {}", connection.kind, connection.name)).font(theme::medium(12.5)))
                .sense(egui::Sense::click()),
        );
        if hovered {
            ui.add_space(4.0);
        if connection_icon_button(ui, ConnectionIcon::Delete)
            .on_hover_text("Eliminar conexión")
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            *act = Some(Act::Delete(connection.name.clone()));
        }
        if connection_icon_button(ui, ConnectionIcon::Edit)
            .on_hover_text("Editar conexión")
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            *act = Some(Act::Edit(connection.clone()));
        }
        } else {
            // Keep the row's measured width stable when the hover actions
            // appear, so the surrounding sidebar never jumps sideways.
            ui.add_space(52.0);
        }
        label
    }).inner
}

fn database_icon(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
    let body = rect.shrink2(egui::vec2(2.0, 1.5));
    let stroke = egui::Stroke::new(1.15, theme::muted());
    ui.painter().rect_stroke(body, egui::CornerRadius::same(2), stroke, egui::StrokeKind::Inside);
    ui.painter().line_segment([egui::pos2(body.left(), body.top() + 3.5), egui::pos2(body.right(), body.top() + 3.5)], stroke);
    ui.painter().line_segment([egui::pos2(body.left(), body.center().y), egui::pos2(body.right(), body.center().y)], stroke);
}

enum ConnectionIcon { Add, Edit, Delete }

fn connection_icon_button(ui: &mut egui::Ui, icon: ConnectionIcon) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(24.0, 20.0), egui::Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, egui::CornerRadius::same(3), theme::hover());
    }
    let center = rect.center();
    let color = if matches!(icon, ConnectionIcon::Delete) { theme::removed() } else { theme::text() };
    let stroke = egui::Stroke::new(1.35, color);
    match icon {
        ConnectionIcon::Add => {
            ui.painter().circle_stroke(center, 6.0, stroke);
            ui.painter().line_segment([center - egui::vec2(3.0, 0.0), center + egui::vec2(3.0, 0.0)], stroke);
            ui.painter().line_segment([center - egui::vec2(0.0, 3.0), center + egui::vec2(0.0, 3.0)], stroke);
        }
        ConnectionIcon::Edit => {
            ui.painter().line_segment([center + egui::vec2(-4.0, 4.0), center + egui::vec2(4.0, -4.0)], egui::Stroke::new(2.4, color));
            ui.painter().line_segment([center + egui::vec2(-4.5, 4.5), center + egui::vec2(-1.5, 3.7)], stroke);
        }
        ConnectionIcon::Delete => {
            let bin = egui::Rect::from_center_size(center + egui::vec2(0.0, 1.5), egui::vec2(9.0, 10.0));
            ui.painter().rect_stroke(bin, egui::CornerRadius::same(1), stroke, egui::StrokeKind::Inside);
            ui.painter().line_segment([egui::pos2(center.x - 5.0, center.y - 5.0), egui::pos2(center.x + 5.0, center.y - 5.0)], stroke);
            ui.painter().line_segment([egui::pos2(center.x - 2.0, center.y - 7.0), egui::pos2(center.x + 2.0, center.y - 7.0)], stroke);
        }
    }
    response
}
