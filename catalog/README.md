# The Data catalog

Patina's Data catalog: one TOML file per public dataset, compiled into the
app and the server.

- **[Every dataset, with body site, stain, size and licence](../docs/datasets.md)**
- [How the catalog works and the entry format](../docs/reference/catalog.md)

| Here | What it is |
| --- | --- |
| `<id>.toml` | A dataset: where it is published, its licence and citation, and how its files map to cases and slides |
| `tables/` | The slide and scan lists of the Imaging Data Commons datasets |
| `lists/` | What is shared by all: the terms filters offer (`filters.toml`), patient fields, annotation labels, markers |
| `gene-sets/` | Genes to see together on spatial runs, from the datasets' papers ([format](../docs/reference/gene-sets.md)) |
| `locks/` | Saved file lists (address, size, checksum) of some of the others |

`scripts/make-idc-entries.py` writes the Imaging Data Commons entries and their
tables, so change the script rather than those files. After adding or changing
any entry, update the dataset list:

```sh
PATINA_UPDATE_DOCS=1 cargo test -p patina-catalog --test datasets_page
```
