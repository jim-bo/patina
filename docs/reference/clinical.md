# Patient and sample data

A project can hold tables about its patients and their samples: age, stage,
grade, follow-up. They are joined to a slide by its **Case** value and to a
scan by its Patient ID, so one search can run over every study in the project.

Two layers are kept apart:

- **What was published.** Every column and value of a table is stored as it is
  in the file. The exception is a column that may identify a person, which is
  left out unless someone asks for it.
- **What can be compared.** A mapping says which column gives which **shared
  field**, and what its values mean. The comparable value is worked out when it
  is read, and is always shown with the published one. A mapping can be put
  right later without importing again.

No specialist has checked the field list or the mappings. They come from the
publishers' own descriptions.

## Where the files are

| File | Holds |
| --- | --- |
| `catalog/lists/fields.toml` | The shared fields: a fixed id, what the field means, its unit or its values with NCI Thesaurus codes, and names its columns often have |
| `catalog/clinical/<table>.toml` | One published table: where it is, its licence and where that was read, the studies it is about, its columns and notes on what can't be compared |
| `catalog/clinical/copies/<table>.tsv` | Patina's own copy of a table that can't be read from its publisher |

Patina reads a table from its publisher when someone adds it, and stores it in the
project with its licence and citation. Four tables of HTAN are read from
[copies in Patina](#copies-kept-in-patina) instead.

| Study | Table | Licence |
| --- | --- | --- |
| TCGA, all studies in the catalog | Patients and samples, from the Genomic Data Commons | Open data; don't try to identify anyone |
| SurGen, SR386 and SR1482 | Patients, from BioStudies | CC BY 4.0 |
| HTAN, the five studies in the catalog | Patients, diagnoses, follow-up, treatments, molecular tests, exposures and family history, from the Imaging Data Commons | Open data, no licence stated for the tables |
| HTAN, the images on Synapse (electron microscopy, Visium) and at the General Commons | Patients and diagnoses, from NCI's General Commons | Open data, no licence stated for the tables |
| HTAN, the images of Boston, Dana-Farber and Vanderbilt at the General Commons | Patients and diagnoses, and the specimen each slide shows, from HTAN's portal (copies) | Open data, no licence stated for the tables |
| HTAN Boston | Patients with bronchial biopsies, from Beane et al. 2019, and the grade of each biopsy, from GEO (copies) | CC BY 4.0 for the paper; open data in GEO |
| HTAN Vanderbilt | Specimens of colorectal polyps with the patients' ages, from the supplement of Chen et al. 2021 | CC BY-NC-ND 4.0 |
| Duke breast MRI | Patients, from TCIA | CC BY-NC 4.0 |
| NSCLC-Radiomics | Patients, from TCIA | CC BY-NC 3.0 |

The last two rows are studies of scans. See [Scans in a project](#scans-in-a-project)
for how their patients join.

HTAN's tables differ in how much they say. Vanderbilt's 30 patients have sex and
vital status there, but no age, diagnosis, stage or grade. The study's paper gives
the age of 28 of them. No centre gives survival
time in a form that can be compared, so there is no survival curve for HTAN. The
results of molecular tests are on each patient's page, but you can't filter by a
gene.

The General Commons has all the patients of the HTAN images on Synapse, and is
asked without signing in. What it says of them differs by centre:

| Images | Patients | Age | Sex | Diagnosis | Grade | Vital status |
| --- | --- | --- | --- | --- | --- | --- |
| Electron microscopy overviews, OHSU | 10 | 0 | 10 | 10 | 3 | Not compared |
| Electron microscopy stacks, OHSU | 11 | 0 | 11 | 11 | 4 | Not compared |
| Visium, lung | 8 | 8 | 8 | 8 | 8 | 7 |
| Visium, ovary | 10 | 9 | 10 | 10 | 10 | 10 |
| Visium, WUSTL | 79 | 63 | 53 | 77 | 18 | 12 |
| Visium, Vanderbilt | 22 | 0 | 16 | 0 | 0 | 6 |

Vital status is not compared for OHSU, because this source and HTAN's own table
disagree about the one patient who is in both.

For the images at the General Commons itself, all 1,495 patients are found. Those of
Boston, Dana-Farber and Vanderbilt come from HTAN's portal, because the General
Commons lacks 104 of them:

| Images | Patients | Age | Sex | Diagnosis | Grade | Vital status |
| --- | --- | --- | --- | --- | --- | --- |
| `htan-bu-he` | 179 | 103 | 175 | 55, and 381 slides | 41 | 98 |
| `htan-bu-multiplex` | 6 | 6 | 6 | 4 | 4 | 5 |
| `htan-chop-multiplex` | 9 | 0 | 2 | 2 | 0 | 0 |
| `htan-dfci-multiplex` | 56 | 30 | 56 | 56 | 28 | 56 |
| `htan-duke-cores` | 510 | 510 | 510 | Not compared | 480 | 487 |
| `htan-duke-he` | 248 | 248 | 248 | Not compared | 248 | 0 |
| `htan-duke-multiplex` | 102 | 95 | 95 | Not compared | 91 | 91 |
| `htan-hms-he` | 97 | 53 | 97 | 90 | 39 | 39 |
| `htan-hms-multiplex` | 160 | 114 | 160 | 153 | 96 | 86 |
| `htan-htapp-he` | 5 | 5 | 5 | 5 | 4 | 5 |
| `htan-htapp-multiplex` | 29 | 18 | 29 | 29 | 15 | 21 |
| `htan-msk-multiplex` | 63 | 37 | 61 | 61 | 37 | 37 |
| `htan-ohsu-multiplex` | 33 | 0 | 33 | 32 | 6 | Not compared |
| `htan-srrs-he` | 16 | 16 | 16 | 16 | 9 | 0 |
| `htan-stanford-multiplex` | 19 | 0 | 17 | 4 | 0 | 0 |
| `htan-tnp-sardana-he` | 1 | 1 | 1 | 1 | 1 | 1 |
| `htan-tnp-sardana-multiplex` | 2 | 1 | 2 | 1 | 1 | 1 |
| `htan-tnp-tma-multiplex` | 51 | 44 | 51 | 42 | 30 | 0 |
| `htan-vanderbilt-he` | 50 | 0 | 50 | 0 | 0 | 30 |
| `htan-vanderbilt-multiplex` | 65 | 0 | 60 | 0 | 0 | 34 |
| `htan-wustl-he` | 21 | 21 | 21 | 21 | 21 | 21 |
| `htan-wustl-multiplex` | 32 | 27 | 27 | 31 | 16 | 9 |

The General Commons lists them in two studies that don't agree. For 481 of the 598 Duke patients who
are in both, one says ductal carcinoma in situ where the other says ductal
carcinoma, so Patina shows no diagnosis for Duke. For the other atlases it uses the
study that says more. An age of 0 or 18 is a placeholder there and is read as not
stated.

## Copies kept in Patina

HTAN's portal shows more than the General Commons does, but the files it offers
could not be fetched on 2026-12-30: their address led nowhere. So Patina has a copy
of what the portal's pages showed that day, for the three centres that needed it.
Two more copies hold tables of Boston's bronchial biopsies.
`scripts/make-htan-portal-tables.py` makes all four and says what it leaves out.

| Copy | Rows | What it adds |
| --- | --- | --- |
| `htan-portal-patients` | 301 patients | Age, diagnosis, grade, stage and vital status, where the centre gave them |
| `htan-portal-slides` | 1,536 slides | The specimen each slide shows, and what kind of tissue it is |
| `htan-bronchial-patients` | 49 patients | Age, sex, smoking, earlier lung cancer and COPD |
| `htan-bronchial-grades` | 334 biopsies on 335 slides | The grade, from normal to severe dysplasia |

- **A diagnosis can belong to a slide.** Biopsies of one patient differ, so a
  biopsy's grade is given to its slides and never to the patient.
- **The portal's Normal and Premalignant are not compared.** It calls 47 slides
  premalignant whose biopsies were graded normal, and one normal that was graded
  severe dysplasia. Both words are shown as published.
- **The portal corrected 27 of our patients.** The General Commons gives the number
  of a biopsy as the patient's in 26 cases, and lists one slide under another
  patient. The catalog follows the portal.
- **One patient's sex differs** between the paper and the portal. The patient's page
  shows both.
- **A copy does not follow later corrections.** Its date is in the table's notes.

## The format of a published table

```toml
schema = 1
id = "nsclc-radiomics"             # fixed: a stored table has it
name = "NSCLC-Radiomics: clinical data"
datasets = ["nsclc-radiomics"]     # catalog ids whose patients it has
format = "csv"                     # csv, xlsx, parquet, gdc or general-commons
url = "https://..."                # the table itself
page = "https://..."               # the publisher's page about it
licence = "CC-BY-NC-3.0"
licence_seen = "Listed for this file on the page, 2026-12-26"
citation = "..."
patient = "PatientID"              # the column that names the patient
notes = ["What a reader has to know before comparing."]

[[columns]]
source = "Overall.Stage"           # exactly as published
field = "stage"                    # an id from the field list
detail = "clinical"                # what to know to compare it

[[columns]]
source = "deadstatus.event"
field = "vital-status"
values = { "1" = "dead", "0" = "alive" }
```

`copy` names a file of `catalog/clinical/copies/` to read instead of `url`, which then
says where it was copied from. `values` gives each published value the field's value it stands for. An empty
text means "not stated", and `*` is every value not named. `scale` turns a
number into the field's unit. `before` is put in front of the patient's number
where the slides' cases have more than the table does. A table of samples has
`level = "sample"` and names its `sample` column. A spreadsheet has a `sheet`,
a `header_row` and a `first_row`. A table kept in several files with the same
columns, such as one for each centre, lists what tells them apart in `parts`,
and its `url` has `{part}` in that place. `gdc` and `general-commons` are services:
they are asked about the project's patients alone, and `general-commons` needs the
number of the `study` there.

## Tables that Patina measured

[Measuring outlines on CT](../features.md) on a server adds a table for each
structure. Such a table has a mark, `measured`, that says how to read it:

| Key | Says |
| --- | --- |
| `by`, `version` | The program that measured, and its version |
| `scan_column` | The column that names the scan. A patient with several scans has a row for each |
| `outlines_column` | The column that says who or what drew the outline |
| `checked_column` | The column that says whether a person checked the outline: `yes`, `no` or `not stated` |
| `units` | Every measured column with its unit, empty for a number without one |
| `counted` | For numbers counted from cells: what was asked for (`ask`), each slide's cells as they were then (`cells`), and the slides whose cells have been saved again since (`changed`) |

A measured number is asked for by its **field**, `measured:<table id>/<column>`,
wherever a shared field can be named: `measured:features-ct-liver/shape_volume`.
It belongs to a patient only if the row's scan or slide is theirs too, not by the
patient's number alone.

Measured columns give no shared field. A table without the mark is one that
somebody imported.

## Rules

- **A patient number is not enough.** Plain numbers repeat between studies. A
  published table reaches only slides that came from its own studies.
- **Not stated is not "no".** A patient whose value is missing passes no
  condition on that field, `!=` included.
- **A value that does not fit stays visible** as published, and is left out of
  comparisons. In NSCLC-Radiomics a few patients have T5, N4 or M3, which no
  one can explain any more.
- **A sample's values stay with the sample.** TCGA has slides of kidney without
  tumour beside those of the tumour. They are told apart by sample type. A
  slide belongs to a sample when its name begins with the sample's, or its
  `Sample` value says so.
- **`detail` travels with the value**: pathologic or clinical stage, age at
  diagnosis or at surgery, the grading system. Two values with different
  details are not the same measurement. The staging edition is a field of its
  own, because stages from different editions can differ for the same tumour.
- **Where tables disagree**, the first one is shown and the others' values are
  listed with it.

## On screen

A project has a **Summary** and a **Patients** tab, in the browser and in the Mac
app. A filter set in one stays on in the other and in the project's images
(**Images** in the browser, **Slides** in the app).

- **Patient data…** in the browser, and **Where the values come from** under the
  Summary in the app, list the project's tables, add the published tables of
  its studies, and import a file. Before anything is stored, the import says
  how many patients match, which columns were left out because they may identify
  a person, and which columns look like shared fields. You can untick a match,
  and match another column by hand. Adding and removing a table can be undone.
- **Summary** has a chart for every shared field with a value. Click a bar to
  show only those patients. Where the value is stated for a biopsy or another
  sample, only the slides of samples that fit are shown. Green is the patients who fit, grey is all of them.
  A field's own chart leaves out the filter on that field, so its other bars
  keep their counts.
  **Primary site** and **Sample site** are charted by organ, so "Upper lobe, lung"
  and "Lung, NOS" are one bar, and two names of one ICD-O-3 diagnosis are one
  bar too ([shared terms](catalog.md#shared-filter-terms)). The Patients tab and a
  patient's page have the study's own words.
- **Overall survival** appears when the project has both **Vital status** and
  **Survival or follow-up time**. It is a Kaplan-Meier estimate, with how many
  patients are still followed under it. Compare the values of a field (at most
  five), or the patients who fit with everyone else, and it adds a log-rank
  test. Nothing is adjusted for age, treatment or anything else, and different
  studies may count from different days (`detail` says which).
- **Patient by patient** sets two numbers against each other, with a dot for
  each patient. Click a dot to open its patient.
- **Patients** is a table that sorts by any shared field. A patient's page has
  their scans and slides together, the shared fields, and every column of every
  table as published, with what to know about that table. Where a table has several rows for the patient, such as
  one for each test, they are one entry: first what is the same in all rows,
  then a line for each with the columns that differ.
- **Treatments.** The shared field **Treatment before surgery or sampling** says
  nothing about what came later, and a "No" says so beside it. Where a table
  names a treatment the patient had, **Treatments** beside it opens that
  table. Patina finds such a table by its columns' names, so if none is pointed
  to, that isn't evidence that the patient was untreated.
- **Images without a patient.** A slide with no `Case`, or a scan with no Patient
  ID, is in no count. Summary and Patients say how many there are, with a way
  to them.
- **Patients without an image.** A patient in a table whom no slide or scan is
  of is in no count either. Summary and Patients say how many there are and name
  the first of them, also when you search for their name.
- **Save as a table** on the Patients tab saves the patients who fit as CSV: a
  column for each shared field, with how it was stated where that is known, and
  for each measured number shown. With **Only what a person checked** ticked,
  another column counts the measured outlines that were left out. The file has the patients' names as the
  project has them. A server's access log notes it as an export.

### Measured numbers

Once Patina has [measured outlines](../features.md) or [counted the cells on
slides](#cells-on-slides), **Add a measurement** in
the Summary and Patients tabs puts a number, such as the volume of the liver, beside
the patients' own: a chart to filter by, a number for the plot, a field to compare
survival by (split at the median), and a column to sort by and save.

- **Each scan stands by itself.** A patient with two scans counts under both
  values in the chart, has two dots in the plot, two numbers in the list and two
  rows in the saved table. Patina doesn't pick one or take a mean. In a survival
  comparison such a patient is in no group, unless both values are the same.
- **Two measured numbers** are set against each other when they are of the same
  scan, or when the patient has only one of each.
- **Who drew the outline matters.** Each chart says how many of its outlines, or
  of the slides whose cells were counted, a person checked, and **Only what a person checked** leaves out the others.
  The list says "not checked", or "not stated if checked", under each such
  number. A patient whose numbers were all left out then has "not checked" in the list,
  not the dash of a patient who wasn't measured.
  The saved table says it in every row.
- **Look before you test.** With hundreds of numbers for each organ, some will
  split survival by chance. A small log-rank p for a number that you picked
  because it looked good is not evidence.

View-only sites have no patient data.

### Cells on slides

**Count cells on slides…** puts the cells that were [detected](../analysis.md)
on the project's slides beside the patients. In the browser it is under
**Patient data…**, in the Mac app under **Where the values come from** at the
end of the Summary tab. It detects no new cells. Each slide gets a row with:

- how many cells were counted, and what found them;
- the share of each cell class, and of the cells positive for each marker that
  has a [threshold](../multiplex.md), in % of all the cells counted;
- how many cells there are per mm², in all and of each class, where the area is
  known.

**Which cells** says where to count: all detected cells of a slide, or only
those in the outlines of one annotation class, such as `Tumor`. Each choice has
a table of its own, and counting again replaces the rows of the same slides.
You can undo it in the window in which you did it, and remove the table later.

The numbers belong to the slide. When you set or change its **Case**, they go
with it to the new patient, and when you remove the case they are left out until it has one again.

- **A density needs an area.** Without a class of outline there is one only for
  slides whose cells were detected inside outlines, because a whole slide has
  bare glass on it. With a class, there is none on a slide where the cells were
  searched for in only part of the outlines, or where nothing says where they
  were searched for. Of the cells that come with a public dataset, the
  [TCGA nuclei](catalog.md#nuclei-from-the-imaging-data-commons-detection-layers)
  say it and ORION's don't. There is also none where the makers marked a slide's
  cells as not acceptable. The report lists those slides, and the ones left out: without a case, without cells (or both, and then it says both) or without
  such an outline.
- **Overlapping outlines are counted once.** A cell is in an outline if its
  centre is. The part of an outline that is off the slide counts for nothing.
- **Cells that change later.** When a slide's cells are found or classified
  again, its numbers stay as they were counted. The list, the patient's page,
  the chart and the saved table then say that they were counted before the cells
  changed, and **Count again** above the list brings them up to date. It goes by
  when the cells were last saved, so it also says so of a change that you undid.
  Numbers that an earlier version of Patina counted don't say it until you
  count them again.
- **An empty value is not zero.** A slide without any cell of a class gets 0 if
  the same model gave classes to its other cells and found that class on another
  slide. Otherwise the value is empty: nobody looked for it.
- **Nobody has checked the cells.** The numbers are as good as the detection
  and the outlines. Look at some slides first, and compare only slides on which
  cells were found in the same way: **Cells found by** in the saved table says
  how.
- **Neighbourhoods go there too.** [Group every slide…](../neighbourhoods.md#compare-slides) adds the share of each group on each slide.
- **Distances go there too.** [Measure every slide like this…](../spatial.md#every-slide-of-a-project)
  puts how near two classes lie, and densities along a border, in tables of
  their own.
- In a project that is [read independently](../server.md), only outlines that
  you may see are counted.

## Across projects

The same summary, filter and list also cover the patients of all your projects
together:

- **in the browser**, under **Projects > Patients in all projects**: every
  project you may see on that server;
- **in the Mac app**, in the **Summary** and **Patients** tabs of the slide
  library: every project on that computer.

Projects without a table of patient data are left out. **Study** is a chart
there, and you can filter and compare survival by it. A project with several
studies has it too.

Who counts as one patient:

- **A patient of a public study is one person**, however many projects have
  them. What the projects' tables say is put together, and where they disagree
  the other values are listed. On a server, their images are counted in the
  project that has the most of them.
- **Other patients are counted in each project**, because two projects can use
  the same name for two people. In the slide library, where a slide in two
  projects is one slide, sharing a slide under the same name makes them one
  patient.
- **One name in two studies of a project is two patients**, and so is a name in
  a public study and in slides of your own. Nothing says whether they are the
  same person, so each counts as a patient. Choose one study to leave the others
  out. The
  **Summary** and **Patients** tabs and the patient's page say so; agents get
  it as `namesakes`. The **Images** tab puts the images of one name together.

Different studies measure differently, and a difference between them can come
from who was enrolled or how long they were followed. Read `detail` before you
compare.

## Scans in a project

On a server, a patient's scans come from two places:

- the server's own DICOM archive, for studies filed in the project;
- a public study in the catalog. Adding the study with `catalog_load` notes
  which scans it has and copies none of them. They are read from the NCI
  Imaging Data Commons when someone opens them.

A scan joins the slides of the same patient when both come from the same study
and the slide's Case is written exactly as the scan's Patient ID. The same name
in two studies is two patients. Projects kept on your own computer hold slides
only; a server's project shows its scans in the app too.

## With an AI agent

An agent connected over [MCP](../mcp.md) can fill the tables, and Patina tells
it when there is something to fill. When a project has slides of a study but no
patient data for them, these replies say so under `patient_data_missing` (or
`missing`), with the next step for each study:

| | `patina-desktop` | `patina-server` |
| --- | --- | --- |
| Where it is told | `project_info`, `catalog_add_to_project` | `patient_data`, and the finished `catalog_load` job |
| Add a table Patina knows | `clinical_add_published` | `add_published_patient_data` |
| Add a table the agent found, or a person has | `clinical_import` (a file) | `import_patient_data` (the table as text) |
| The shared fields | `clinical_fields` | `patient_fields` |
| Find patients | `clinical_patients` | `find_patients` |
| Count patients and compare their survival | `clinical_summary` | `summarise_patients` |
| Measured numbers, in either | `measured`, with ids made from `clinical_tables` | `measured`, with the `field`s in `patient_data` |
| Count the cells on slides into the patient data | `clinical_count_cells` | `count_cells` |
| Save the patients as CSV | `clinical_export` | |
| Do either for all projects | `all: true` | leave out `project` |

- **For a public study without a known table**, the agent gets the study's
  page, its citation and a few of its case names, and is asked to look in the
  supplementary tables and the archives. It should give the page and licence of
  what it finds; the import warns when they are missing.
- **For slides that came from no public study**, it is told to ask the person
  for a table and not to look for the patients anywhere else.
- **It shows the person the mapping first.** `dry_run` tells how many patients
  match and which columns could give a shared field. No column is mapped unless
  it is passed.
- **It cannot keep a column that may identify a person.** Only a person can, in
  the app.
- **It copies tables, not text.** Patina can't check this: a value that an agent
  read out of a paper's text looks like any other. Compare the table with its
  page before you rely on it.

## Adding a study

1. Find the table at its publisher, and read the licence of the table itself.
   It can differ from that of the images.
   Read the table from there. Keep a copy only if that can't work and the licence
   allows it, with a script that makes it.
2. Read the publisher's description of the columns. Leave out a value whose
   meaning is not written down, and say so in `notes`.
3. Write `catalog/clinical/<id>.toml` and list it in
   `crates/patina-core/src/clinical_import.rs`.
4. Run `cargo test -p patina-catalog clinical -- --ignored --nocapture`. It
   reads every table from its publisher and prints how many values fit each
   field and which do not.
