-- OpenFormula canonical SQLite schema (bundled as data/openformula.sqlite).
--
-- Mirrors the reverse-engineered PPG EFB model (docs/efb-data-model.md), simplified for
-- read-only lookup. Every data table carries `source_id` so several imported datasets
-- (PPG EFB distributions, later X-Rite ColorDesigner / FM ColorPro) can coexist;
-- ids are only unique within a source. Colorant systems, colorants and can sizes are global
-- in EFB, but they are namespaced by source here too, since other vendors define their own.
--
-- Amount encoding (identical to EFB): volume = amount / amount_uom, in `units`
-- ('FluidOunces' | 'Milliliters' | 'MetricOunces').

PRAGMA foreign_keys = ON;

CREATE TABLE meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);   -- schema_version, built_at, etl_version, ...

CREATE TABLE sources (
    id           INTEGER PRIMARY KEY,     -- OpenFormula-assigned
    kind         TEXT    NOT NULL,        -- 'ppg-efb' | 'xrite-colordesigner' | 'xrite-fm-colorpro'
    name         TEXT    NOT NULL,        -- display name, e.g. 'PPG FormulaPro (CANADA)', 'SICO'
    external_key TEXT,                    -- EFB Source.Key / X-Rite part number (e.g. 'CF705-2198')
    version      TEXT,                    -- dataset revision, when known
    origin       TEXT                     -- where it came from (EFB Source.Id, database name, ...)
);

CREATE TABLE source_config (               -- EFB Configuration (AvailableCanSizesFlag, DefaultCanSize, ...)
    source_id INTEGER NOT NULL REFERENCES sources(id),
    key       TEXT    NOT NULL,
    value     TEXT    NOT NULL,
    PRIMARY KEY (source_id, key)
);

CREATE TABLE languages (
    id      INTEGER PRIMARY KEY,           -- EFB Language.Id (9 en, 10 es, 12 fr)
    name    TEXT NOT NULL,
    culture TEXT NOT NULL                  -- 'en' | 'es' | 'fr'
);

CREATE TABLE colorant_systems (
    source_id       INTEGER NOT NULL REFERENCES sources(id),
    id              INTEGER NOT NULL,
    name            TEXT    NOT NULL,
    increments      INTEGER NOT NULL,       -- display denominator (48 → "Y" = 48ths)
    increment_label TEXT    NOT NULL,
    rounding_factor REAL,                   -- NULL → default 0.125
    PRIMARY KEY (source_id, id)
);

CREATE TABLE colorants (
    source_id          INTEGER NOT NULL,
    id                 INTEGER NOT NULL,
    colorant_system_id INTEGER NOT NULL,
    code               TEXT    NOT NULL,   -- EFB Colorant.Name, e.g. 'LX'
    sort_order         INTEGER NOT NULL,
    rgb                INTEGER,            -- 0xRRGGBB swatch, NULL if unknown
    PRIMARY KEY (source_id, id),
    FOREIGN KEY (source_id, colorant_system_id) REFERENCES colorant_systems(source_id, id)
);

CREATE TABLE can_sizes (
    source_id  INTEGER NOT NULL REFERENCES sources(id),
    id         INTEGER NOT NULL,           -- EFB: power-of-two bit (AvailableCanSizes bitmask)
    name       TEXT    NOT NULL,
    units      TEXT    NOT NULL,
    amount     REAL    NOT NULL,
    amount_uom INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY (source_id, id)
);

CREATE TABLE products (
    source_id INTEGER NOT NULL REFERENCES sources(id),
    id        INTEGER NOT NULL,
    name      TEXT    NOT NULL,            -- EFB Product.Line
    series    TEXT,
    PRIMARY KEY (source_id, id)
);

CREATE TABLE product_groups (               -- brands (type 1) / product families (type 2)
    source_id INTEGER NOT NULL REFERENCES sources(id),
    id        INTEGER NOT NULL,
    name      TEXT    NOT NULL,
    type      INTEGER NOT NULL,
    PRIMARY KEY (source_id, id)
);

CREATE TABLE product_group_products (
    source_id        INTEGER NOT NULL,
    product_group_id INTEGER NOT NULL,
    product_id       INTEGER NOT NULL,
    PRIMARY KEY (source_id, product_group_id, product_id)
);

CREATE TABLE product_bases (
    source_id           INTEGER NOT NULL,
    id                  INTEGER NOT NULL,
    product_id          INTEGER NOT NULL,
    name                TEXT,               -- e.g. 'MIDTONE'
    code                TEXT    NOT NULL,   -- EFB ComponentABase, e.g. '7-375'
    code_b              TEXT,               -- EFB ComponentBBase (2K products)
    available_can_sizes INTEGER NOT NULL,   -- bitmask of can_sizes.id
    nominal_fill        REAL    NOT NULL,
    min_fill            REAL,
    max_fill            REAL,
    PRIMARY KEY (source_id, id),
    FOREIGN KEY (source_id, product_id) REFERENCES products(source_id, id)
);

CREATE TABLE color_groups (                 -- fan decks / collections
    source_id INTEGER NOT NULL REFERENCES sources(id),
    id        INTEGER NOT NULL,
    name      TEXT    NOT NULL,
    type      INTEGER NOT NULL,             -- 1 Company, 2 Collection
    PRIMARY KEY (source_id, id)
);

CREATE TABLE colors (
    source_id     INTEGER NOT NULL REFERENCES sources(id),
    id            INTEGER NOT NULL,
    number        TEXT    NOT NULL,
    name          TEXT    NOT NULL,
    is_competitor INTEGER NOT NULL DEFAULT 0,
    rgb           INTEGER,                   -- 0xRRGGBB from ColorStandard
    lab_l         REAL,
    lab_a         REAL,
    lab_b         REAL,
    -- EFB search semantics: case/accent-insensitive substring match on "number~name".
    -- Lowercased, diacritics stripped; base + every localized variant, one per line.
    search_key    TEXT    NOT NULL,
    PRIMARY KEY (source_id, id)
);

CREATE TABLE color_group_colors (
    source_id      INTEGER NOT NULL,
    color_group_id INTEGER NOT NULL,
    color_id       INTEGER NOT NULL,
    PRIMARY KEY (source_id, color_group_id, color_id)
) WITHOUT ROWID;
CREATE INDEX color_group_colors_by_color ON color_group_colors(source_id, color_id);

-- Localized names (EFB *Label tables). entity: 'color' | 'product' | 'product_base' |
-- 'color_group' | 'can_size' | 'comment'.
CREATE TABLE labels (
    source_id   INTEGER NOT NULL,
    entity      TEXT    NOT NULL,
    id          INTEGER NOT NULL,
    language_id INTEGER NOT NULL,
    name        TEXT,
    number      TEXT,                        -- colors only
    PRIMARY KEY (source_id, entity, id, language_id)
) WITHOUT ROWID;

CREATE TABLE formulas (
    source_id          INTEGER NOT NULL,
    id                 INTEGER NOT NULL,
    version            INTEGER NOT NULL,
    colorant_system_id INTEGER NOT NULL,
    can_size_id        INTEGER NOT NULL,     -- the can size the amounts are defined for
    notes              TEXT,
    PRIMARY KEY (source_id, id, version)
) WITHOUT ROWID;

CREATE TABLE formula_components (
    source_id       INTEGER NOT NULL,
    formula_id      INTEGER NOT NULL,
    formula_version INTEGER NOT NULL,
    colorant_id     INTEGER NOT NULL,
    units           TEXT    NOT NULL,
    amount_uom      INTEGER NOT NULL,
    amount          REAL    NOT NULL,
    PRIMARY KEY (source_id, formula_id, formula_version, colorant_id)
) WITHOUT ROWID;

-- "For colour C in product P: use base B, formula F@V." One row per colorant system.
CREATE TABLE product_formulas (
    source_id       INTEGER NOT NULL,
    product_id      INTEGER NOT NULL,
    color_id        INTEGER NOT NULL,
    product_base_id INTEGER NOT NULL,
    formula_id      INTEGER NOT NULL,
    formula_version INTEGER NOT NULL,
    PRIMARY KEY (source_id, color_id, product_id, formula_id, formula_version)
) WITHOUT ROWID;
CREATE INDEX product_formulas_by_product ON product_formulas(source_id, product_id, color_id);

CREATE TABLE comments (
    source_id INTEGER NOT NULL,
    id        INTEGER NOT NULL,
    text      TEXT    NOT NULL,
    PRIMARY KEY (source_id, id)
);

CREATE TABLE formula_comments (
    source_id       INTEGER NOT NULL,
    formula_id      INTEGER NOT NULL,
    formula_version INTEGER NOT NULL,
    comment_id      INTEGER NOT NULL,
    PRIMARY KEY (source_id, formula_id, formula_version, comment_id)
) WITHOUT ROWID;

-- ---------------------------------------------------------------------------------------
-- Customer files (from EFB CustomerData). Local store data, not tied to a dataset source.
-- ---------------------------------------------------------------------------------------
CREATE TABLE customers (
    id          INTEGER PRIMARY KEY,
    name        TEXT,
    company     TEXT,
    phone       TEXT,
    email       TEXT,
    address1    TEXT,
    address2    TEXT,
    city        TEXT,
    state       TEXT,
    postal_code TEXT,
    country     TEXT,
    comment     TEXT,
    created_at  TEXT,
    search_key  TEXT NOT NULL              -- normalized name/company/phone/email/city
);

-- A saved formula (EFB "custom formula"): denormalized so it survives dataset updates.
CREATE TABLE custom_formulas (
    id                   INTEGER PRIMARY KEY,
    customer_id          INTEGER REFERENCES customers(id),
    name                 TEXT,
    code                 TEXT,
    source_id            INTEGER,           -- dataset the product/base came from, when known
    product_id           INTEGER,
    product_base_id      INTEGER,
    product_name         TEXT,
    product_series       TEXT,
    base_name            TEXT,
    base_code            TEXT,
    can_size_id          INTEGER,           -- can size the amounts are for (EFB ids)
    colorant_system_id   INTEGER,
    colorant_system_name TEXT,
    increments           INTEGER,
    increment_label      TEXT,
    comments             TEXT,
    job_info             TEXT,
    job_location         TEXT,
    created_at           TEXT,
    modified_at          TEXT,
    search_key           TEXT NOT NULL      -- normalized name/code/product/job/customer
);

CREATE TABLE custom_formula_components (
    custom_formula_id INTEGER NOT NULL REFERENCES custom_formulas(id),
    sort_order        INTEGER NOT NULL,
    colorant_code     TEXT    NOT NULL,
    units             TEXT    NOT NULL,
    amount_uom        INTEGER NOT NULL,
    amount            REAL    NOT NULL,
    PRIMARY KEY (custom_formula_id, sort_order, colorant_code)
) WITHOUT ROWID;

-- Problems the importer noticed but kept (e.g. EFB components with AmountUOM 49).
CREATE TABLE import_issues (
    source_id INTEGER NOT NULL,
    entity    TEXT    NOT NULL,
    entity_id TEXT    NOT NULL,
    issue     TEXT    NOT NULL
);
