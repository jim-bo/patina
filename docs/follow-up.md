# Finding a lesion on the next CT

When a patient has several CTs, Patina can take a [finding](radiology.md#findings) you outlined on one and show you where to look for it on another. You then check the place.

It marks a place, not the lesion. It can't say whether the lesion is still there, how large it is now, or whether a new one has appeared. It is for research, not for diagnosis or for deciding a response to treatment.

## In the browser and the Mac app

The scans must be in the project's [DICOM archive](dicom-server.md), and you need the right to annotate.

In the Mac app, open the project from its server, then a CT from the project's **Scans** tab. The **Findings** panel is on the right, with the same findings as in the browser. CTs opened from a folder on the Mac can't be followed yet.

1. Outline the lesion on one CT with **New finding on this scan**, and click its name under **Findings**.
2. Press **Find it on the CT 85 days later**. Where the patient has several other CTs, choose one first. They are named by how long before or after the scan on screen they were taken; the next one is offered first. Scans with the same name are numbered by date, the oldest first.
3. Wait, or go on working. It usually takes less than a minute, and **Stop** ends it.
4. Click the new **CT to check** button (**CT: to check** in the Mac app). The scan opens at the slice, with a **dashed circle** and a question mark after the name.

Then look in and around the circle, on the slices above and below too, and choose:

| Button | What it does |
| --- | --- |
| **Outline it here** | You draw the lesion as it is now. Your outline takes the circle's place and has a size. If you used the ruler last time, the button is **Measure it here** and gives you the ruler again |
| **It is here, don't outline** | Keeps the place, without a size |
| **Take the circle off** | The lesion is not there, or the circle is wrong |

The circle is 10 mm wider all round than the outline it came from. It has no size on purpose: the old outline on a new scan would read as "unchanged".

If the surroundings look different on the two scans, the card says that the place is less certain.

## When it refuses

It gives the reason and marks nothing when:

- the other scan doesn't reach that part of the body;
- the two scans look too different once laid on each other, such as a chest and a pelvis;
- a slice is missing, the files don't say where the slices are, or the scan isn't a CT;
- the files name two different patients.

You can always outline the lesion on the other scan yourself.

## For agents and programs

On a server: `list_findings` lists a project's findings and `carry_finding` looks for one on another CT, by default the patient's next by date. Poll `job_status`, then read `list_findings` again. A mark with `carried` is a proposed place, and only a person sets `checked`. The same is `POST /api/v1/projects/{p}/findings/{f}/carry`.

In the Mac app: `scans.list`, `findings.list` and `findings.find-next`.

## How it works

Both scans are averaged to voxels of 3 mm. The first is moved, turned, stretched and sheared as a whole until it fits the second, on coarse copies first. Then only the surroundings of the lesion are moved a little further, up to about 3 cm, to take up breathing. It is Patina's own code, with no model, and runs on the server's processor.

If a study has several CT series, Patina starts with the one most like the first: the same description, then the nearest number of slices. It tries up to three.

## How well it works

Tested on 2027-01-01 on [a public set](https://doi.org/10.5281/zenodo.17788162) (CC BY 4.0) in which radiologists followed the same lesions over time: 49 pairs of a lesion on two consecutive CTs of the chest or abdomen, from 12 patients.

| | Result |
| --- | --- |
| The lesion is on the slice proposed | 49 of 49 |
| The middle of the lesion, seen along the body, lies in the circle | 49 of 49 |
| The nearest outlined lesion is the right one | 49 of 49 |
| From the proposed place to the middle of the lesion | median 5 mm, 9 of 10 within 13 mm, at most 19 mm |
| Refused when the scan was cut to end before the lesion | 37 of 37 |
| Refused when given the scan of another patient, same region | 38 of 49 |

What this doesn't show:

- **Few patients.** 49 of 49 is still compatible with missing some: lesions of one patient are alike, and there were only 12.
- **Lesions that vanished** are not in the set, so how the circle reads when nothing is there is untested. So are new lesions.
- **The limit for refusing was chosen on these same scans.** Expect it to refuse some good pairs elsewhere.
- **It can be fooled by another person's scan**, as the last row says. Patina compares the Patient IDs, and nothing else tells it.
- Operations between the scans, a patient lying face down, children, and limbs were not tried.

To repeat it, see [scripts/follow](https://github.com/jim-bo/patina/blob/main/scripts/follow/README.md).
