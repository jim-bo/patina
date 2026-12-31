# Patina

Patina is an open-source viewer for cancer imaging: pathology slides and
radiology scans, in one place. It is written in Rust. It opens slides and DICOM
scans from disk or from a Patina server, draws and edits annotations with QuPath's tools, detects and
measures cells, handles multiplexed images, compares registered slides side
by side, and runs blinded reader studies. AI agents can drive all of it over
MCP.

![The demo slide, zoomed in](screenshots/demo-zoomed.png)

This site is the manual. Its source is the [`docs/`
folder](https://github.com/jim-bo/patina/tree/main/docs) of the
[repository](https://github.com/jim-bo/patina); a Patina server serves the
copy for its own version at `/docs/`.

## Where to start

| You want to | Read |
| --- | --- |
| Choose between the app, a server and a cloud | [Ways to run Patina](ways-to-run.md) |
| Install Patina and open a slide | [Install](install.md) |
| Find your way around the app | [Getting around](getting-around.md) |
| Open a CT, MRI or PET scan | [Radiology: the slice viewer](radiology.md) |
| Organise slides into projects | [The slide library and projects](projects.md) |
| Find public slides and scans to open | [Datasets in the catalog](datasets.md) |
| Detect and measure cells | [Cell detection and measurements](analysis.md) |
| Check and correct what Trident found | [Trident folders](trident.md) |
| Colour cells by a gene, from a Xenium run | [Xenium runs](xenium.md) |
| Colour cells by a gene, from a Visium HD run | [Visium HD runs](visium-hd.md) |
| Measure how near immune cells lie to tumour | [Distances between cells](spatial.md) |
| Group cells by the mix of cells around them | [Cellular neighbourhoods](neighbourhoods.md) |
| Work with multiplexed images | [Multiplex](multiplex.md) |
| Run a server for a lab or a hospital | [Patina on your own hardware](on-premise.md), then [The Patina server](server.md) for groups and settings |
| Try a server on Google Cloud | [Trying a server on Google Cloud](google-cloud.md) |
| Use Patina in a browser | [Patina in the browser](web.md) |
| Connect Claude or another agent | [Driving Patina from an AI agent](mcp.md) |
| Run a reader study | [Reader studies](studies.md) |
| See what runs on a GPU | [Which processors and graphics cards each method runs on](where-methods-run.md) |
| Look up a command | [Command reference](commands.md) |

Patina is in early development (v0.1). The server is optional: the desktop
app works fully on its own.
