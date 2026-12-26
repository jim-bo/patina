# Your cluster over SSH

The desktop app can run cell detection, slide QC and embedding on a Slurm
cluster that you sign in to over SSH. Jobs run under your own account, and
nobody has to install a service or open a port. For a Patina
server that shares a cluster among people, see [Compute](compute.md).

It works while your computer can reach the cluster, over a VPN or not. When it
can't, submitted jobs go on, and Patina brings the results when the connection
is back, even if you closed the app in between.

## Set up the cluster side

Do this once, in your own terminal on the cluster:

1. Put `patina-server` in a folder the compute nodes also see, such as
   `~/patina`. It is in the Linux download of a
   [release](https://github.com/jim-bo/patina/releases). Use the
   same version as your app. It runs on Red Hat, Rocky and Alma Linux 8 and
   newer, and on Ubuntu 20.04 and newer (glibc 2.28; `ldd --version` tells you
   what the cluster has). Releases up to 0.2.1 need glibc 2.35: with those, build
   it on the cluster. For NVIDIA GPUs, build it with `--features cuda`
   ([on a GPU](analysis.md#on-a-gpu)).
2. Download the models:
   `~/patina/patina-server --data ~/patina models download`. The threshold detector
   and slide QC need none.

If your site runs programs in containers, use one that has `patina-server` in it,
and give Patina the command that starts it.

## Add it in Patina

Open **Analyze > Clusters…** and press **Add a cluster…**.

| Setting | What to give |
| --- | --- |
| Address | What you type after `ssh`: `me@login.example.org`, or a name from your `~/.ssh/config` (jump hosts work) |
| Folder there | Where a run's files go. The compute nodes must see it |
| patina-server | Where the program is |
| Models folder | Where you downloaded the models |
| Container command | Such as `apptainer exec --nv ~/patina/patina.sif`, or nothing |
| Slurm options | As in your own job scripts: `--partition gpu --gres gpu:1 --time 4:00:00` |
| Run networks on | The processor or an NVIDIA GPU |
| Data it may have | The most private data your site approved the cluster for |
| Folders both see | A folder on your computer and the same one on the cluster |

**Signing in.** Patina uses the SSH that is on your computer. It can use your own set-up, or
a key made for it: press **Make a key**, then add the line it shows to
`~/.ssh/authorized_keys` on the cluster, or to your site's page for SSH keys.
The private half never leaves your computer. It is locked with a passphrase
that only the keychain knows, and the line on the cluster keeps the key from
forwarding connections or opening a terminal. To shut Patina out, delete that line.

Patina never types a password and never accepts an unknown computer for you.
Connect once in Terminal first, so that you have checked the cluster's
fingerprint. If your site asks for a second factor every time, keep a shared
connection open in Terminal (`ControlMaster` in `~/.ssh/config`), and leave Patina on your own
set-up: it uses that connection.

**Test connection** signs in and tries what a run needs: Slurm, the folder, your
Slurm options and the program. It also learns which models are there.

## Run something

- **Detect cells…**: choose the cluster under **Run on**. Take the selected area, the whole slide, or
  all the slides you selected.
- **Slide QC…**: choose the cluster under **Run on**.
- **Embed with**, in the Clusters window, once the test found an encoder. The
  files stay on the cluster, in `results` in the folder you gave; each slide's
  key-values say where.

A run is one Slurm job that does its slides one after another. The Clusters
window shows each run and can cancel it. Results go onto the slides by
themselves, as each slide is finished. Runs take slides of the library on your
computer; slides on a Patina server run where that server says.

An agent can start a run on a cluster you set up (`cluster.run`), after you
said yes on screen. It can't add or change clusters.

## Where your slides go

- A slide in a **folder both see** is read there. Nothing is copied.
- A slide at a **public address** is read from there by the compute node.
- Any other slide is **copied** to the cluster for the run and deleted when the
  run is over. Formats of several files, such as MRXS and DICOM, are not
  copied: put them in a folder both see.

Only slides within **Data it may have** go. A file on your computer counts as
identified, unless its storage location or its own tag
[says otherwise](compute.md#where-data-may-go), so for local files you choose
**Identified** or put them in a tagged location. Copies get a number as
their name, and the job gets the pixel size and channel names, not the slide's name, tags or
other key-values. The copied file itself is unchanged: its label image and what the scanner
wrote in it go along.

If you cancel or a run fails while the cluster is out of reach, its folder there
is removed at the next connection.

## When something goes wrong

| What you see | What to do |
| --- | --- |
| No connection to the cluster | Is the VPN on? Patina keeps trying, less often as time goes by |
| It does not take Patina's key | Add the line to `authorized_keys`, then press **Try again**. After a refusal Patina stops trying, so that your account is not locked |
| This computer does not know the cluster | Connect once in Terminal and check the fingerprint |
| The program did not run, or is too old | Try the path in your terminal there, with `worker about` after it |
| Slurm did not take the job | The message is Slurm's own. Change the Slurm options |
| Stopped: due to time limit | Ask for more `--time`. Finished slides are kept |

Tested against a small Slurm cluster on one computer, through a real SSH
connection that is cut on purpose. Not yet tested on a site's own cluster, with a GPU there,
or with Apptainer.
