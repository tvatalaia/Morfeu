-- ADR-009 H2: transmissão nova (modo, guarda e camadas). NULL = só troca a NIT (H1).
ALTER TABLE remux ADD COLUMN layout TEXT; -- JSON Layout
