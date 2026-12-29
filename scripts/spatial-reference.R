# Ripley's cross-K and G-cross from spatstat, for scripts/spatial-reference.py:
# reads its cells and outline as JSON and writes the curves.
suppressMessages({library(spatstat.explore); library(jsonlite)})
f <- commandArgs(TRUE)
q <- fromJSON(f[1])
# Two cells exactly r apart count as within r, but spatstat's steps are
# rounded and can fall a hair short of r. So bring all a hair nearer.
q$um <- q$um * (1 - 1e-9)
q$window <- q$window * (1 - 1e-9)
w <- owin(poly = list(x = q$window[, 1], y = q$window[, 2]))
X <- suppressWarnings(ppp(q$um[, 1], q$um[, 2], window = w, marks = factor(q$class)))
X <- as.ppp(X)  # Drops the cells outside.
# Finer than asked, which Kaplan-Meier needs.
r <- seq(0, max(q$at) * 1.05, by = 0.02)
pick <- match(round(q$at, 2), round(r, 2))
out <- list(version = as.character(packageVersion("spatstat.explore")))
for (p in q$pairs) {
  ij <- strsplit(p, "-")[[1]]
  k <- Kcross(X, ij[1], ij[2], r = r, correction = "border")
  g <- Gcross(X, ij[1], ij[2], r = r, correction = "km")
  out[[p]] <- list(k = k$border[pick], g_km = g$km[pick])
}
out$all <- Kest(unmark(X), r = r, correction = "border")$border[pick]
write(toJSON(out, digits = NA, auto_unbox = TRUE), f[2])
