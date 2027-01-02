# Summary

[Patina](README.md)

# Getting started

- [Ways to run Patina](ways-to-run.md)
- [Install](install.md)
- [Patina on the Mac](mac.md)
- [Getting around](getting-around.md)
- [How Patina should behave](design.md)
- [Guided demos](guided-demos.md)

# Projects

- [The slide library and projects](projects.md)
- [Datasets in the catalog](datasets.md)

# The Viewer

- [Cell detection and measurements](analysis.md)
- [Your cluster over SSH](clusters.md)
- [Trident folders](trident.md)
- [Xenium runs: cells and genes](xenium.md)
- [Visium HD runs: cells and genes](visium-hd.md)
- [Pixel classifier](pixel-classifier.md)
- [Multiplex](multiplex.md)
- [Compare mode: comparing slides](compare.md)
- [Explore mode](explore.md)
- [Distances between cells](spatial.md)
- [Cellular neighbourhoods](neighbourhoods.md)
- [Figure mode](figures.md)
- [Review mode](review-mode.md)
- [Radiology: the slice viewer](radiology.md)
- [Finding a lesion on the next CT](follow-up.md)
- [Outlining anatomy on CT](anatomy.md)
- [Measuring outlines on CT](features.md)
- [Cohort studies: tumour features and survival](cohorts.md)
- [Predicting an outcome from slides](slide-prediction.md)
- [How well each method works](evidence.md)
    - [Benchmarks](benchmarks.md)
- [Which processors and graphics cards each method runs on](where-methods-run.md)
- [Adding a method](new-methods.md)
    - [Outside methods: method.toml](outside-methods.md)

# Work and review

- [My work and review workflows](workflows.md)
    - [How well slide QC works](slide-qc-evidence.md)
    - [Quality checks for multiplex slides](multiplex-qc.md)
- [Review queues](review.md)
- [Reader studies](studies.md)
- [PHI check](phi.md)
    - [How well the PHI check works](phi-evidence.md)

# Setting up a server or a site

- [Patina on your own hardware](on-premise.md)
- [Trying a server on Google Cloud](google-cloud.md)
- [Running a public server](deploy.md)
- [A view-only site](view-only.md)

# How the server works

- [The Patina server](server.md)
- [Patina in the browser](web.md)
- [Single sign-on](sign-in.md)
- [Front page, sign-in page and themes](site.md)
- [Storage locations](storage.md)
- [Compute: Slurm, clouds and other backends](compute.md)
- [Training networks on your slides](training.md)
- [The DICOM archive (in progress)](dicom-server.md)
- [The access log](access-log.md)

# AI and agents

- [Driving Patina from an AI agent (MCP)](mcp.md)
- [Which AI may see patient data](ai-approval.md)
- [PHI mode](phi-mode.md)
- [Notes](notes.md)
- [Claude Code](claude-code.md)

# Reference

- [Commands](commands.md)
- [Server API reference](api.md)
- [Testing Patina](testing.md)

# Background research

- [QuPath and OMERO](reference/README.md)
    - [QuPath](reference/qupath/README.md)
        - [Viewer](reference/qupath/viewer.md)
        - [Annotations](reference/qupath/annotations.md)
        - [Objects and hierarchy](reference/qupath/object-hierarchy.md)
        - [Classifiers](reference/qupath/classifiers.md)
        - [Detection](reference/qupath/detection.md)
        - [Measurements](reference/qupath/measurements.md)
        - [Multiplex](reference/qupath/multiplex.md)
        - [Projects](reference/qupath/projects.md)
        - [Import and export](reference/qupath/import-export.md)
        - [Scripting](reference/qupath/scripting.md)
        - [Extensions](reference/qupath/extensions.md)
        - [UX patterns](reference/qupath/ux-patterns.md)
    - [OMERO](reference/omero/README.md)
        - [Data model](reference/omero/data-model.md)
        - [Organising data](reference/omero/organising-data.md)
        - [Permissions](reference/omero/permissions.md)
        - [Import](reference/omero/import.md)
        - [ROIs](reference/omero/rois.md)
        - [Web viewer](reference/omero/web-viewer.md)
        - [Figure and apps](reference/omero/figure-and-apps.md)
        - [APIs](reference/omero/apis.md)
        - [UX patterns](reference/omero/ux-patterns.md)
    - [Projects compared](reference/projects-compared.md)
    - [Attribution for copied images](reference/ATTRIBUTION.md)
- [Viewer research](reference/viewer-research/README.md)
    - [Synced panes](reference/viewer-research/synced-panes.md)
    - [Lens](reference/viewer-research/lens.md)
    - [Linked statistics](reference/viewer-research/linked-stats.md)
    - [Registration](reference/viewer-research/registration.md)
    - [Data model](reference/viewer-research/data-model.md)
- [Single sign-on](reference/sign-in.md)
- [PHI checks](reference/phi-checks.md)
- [Built-in AI](reference/built-in-ai.md)
- [Bulk import](reference/bulk-import.md)
- [Public datasets](reference/public-datasets.md)
- [Public dataset catalog](reference/catalog.md)
- [Dataset mappings](reference/mappings.md)
- [Gene sets for spatial runs](reference/gene-sets.md)
- [Patient and sample data](reference/clinical.md)
- [Institutional compute status](reference/compute-status.md)
- [Good pathology figures](reference/figure-guidance.md)
