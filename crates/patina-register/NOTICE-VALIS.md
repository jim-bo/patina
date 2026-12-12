# VALIS notice

Patina's automatic registration (`patina-register`) follows the method of
VALIS (Virtual Alignment of pathoLogy Image Series), by Chandler Gatenbee and
colleagues:

> Gatenbee, C.D., Baker, A.-M., Prabhakaran, S. et al. Virtual alignment of
> pathology image series for multi-gigapixel whole slide images. Nature
> Communications 14, 4502 (2023). https://doi.org/10.1038/s41467-023-40218-9

Source: https://github.com/MathOnco/valis (version 1.2.0 was read for this
port). The pipeline (image processing for registration, intensity
normalisation, feature matching with RANSAC for a similarity transform, then
a smoothed dense displacement field for non-rigid alignment, and error
measured from matched features) is VALIS's. The code here is a new Rust
implementation; where it departs from VALIS it says so in the module
documentation. VALIS is distributed under the MIT licence, reproduced here:

```
Copyright (c) 2021-2025 Chandler Gatenbee

Permission is hereby granted, free of charge, to any person obtaining
a copy of this software and associated documentation files (the
"Software"), to deal in the Software without restriction, including
without limitation the rights to use, copy, modify, merge, publish,
distribute, sublicense, and/or sell copies of the Software, and to
permit persons to whom the Software is furnished to do so, subject to
the following conditions:

The above copyright notice and this permission notice shall be
included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE
LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION
OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION
WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
```
