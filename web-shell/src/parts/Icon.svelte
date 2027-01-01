<script>
  let { name, size = 18 } = $props();
  const P = {
    move: "M12 3v18M3 12h18M12 3l-2.5 2.5M12 3l2.5 2.5M12 21l-2.5-2.5M12 21l2.5-2.5M3 12l2.5-2.5M3 12l2.5 2.5M21 12l-2.5-2.5M21 12l-2.5 2.5",
    rect: "M4 6h16v12H4z", ellipse: "M12 5c5 0 9 3 9 7s-4 7-9 7-9-3-9-7 4-7 9-7z", polygon: "M12 3l9 7-4 10H7L3 10z",
    free: "M4 16c0-7 5-11 9-11 5 0 7 3 7 6 0 5-7 3-7 7 0 3 4 2 6 1", point: "M12 21s7-6.5 7-12a7 7 0 10-14 0c0 5.500 7 12 7 12zM12 11.500a2.500 2.500 0 100-5 2.500 2.500 0 000 5z",
    slide: "M4 4h16v16H4zM4 15l5-5 4 4 2-2 5 5", compare: "M12 3v18M4 5h5v14H4zM15 5h5v14h-5z", explore: "M4 4v16h16M8 15h.01M11 11h.01M15 13h.01M17 7h.01M13 7h.01", review: "M5 4h14v16H5zM8 12l3 3 5-6",
    layers: "M12 3l9 5-9 5-9-5zM3 13l9 5 9-5", channels: "M9 9m-5 0a5 5 0 1010 0 5 5 0 10-10 0M15 15m-5 0a5 5 0 1010 0 5 5 0 10-10 0", cells: "M8 8m-4 0a4 4 0 108 0 4 4 0 10-8 0M17 9m-2.500 0a2.500 2.500 0 105 0 2.500 2.500 0 10-5 0M14 17m-3.500 0a3.500 3.500 0 107 0 3.500 3.500 0 10-7 0",
    slides: "M4 5h7v6H4zM13 5h7v6h-7zM4 13h7v6H4zM13 13h7v6h-7z", eye: "M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12zM12 15a3 3 0 100-6 3 3 0 000 6z", off: "M3 3l18 18M10 5.300A9 9 0 0112 5c6 0 10 7 10 7a17 17 0 01-3 3.600M6 7a17 17 0 00-4 5s4 7 10 7a9 9 0 004-1",
    bench: "M4 4v16h16M8 8h5M8 12h9M8 16h3",
    people: "M9 11a3.500 3.500 0 100-7 3.500 3.500 0 000 7zM2.500 20c0-4 3-6 6.500-6s6.500 2 6.500 6M16 4.500a3.500 3.500 0 010 6.500M18 14.500c2.300.8 3.500 2.800 3.500 5.500",
    home: "M4 11l8-7 8 7M6 10v10h12V10M10 20v-6h4v6", folders: "M3 8V5h6l2 2h7v3M3 8v11h15l3-9H6L3 19", scope: "M9 4h5v9H9zM8 16h7M11.500 13v3M14 7a6 6 0 012 12M5 20h14",
    data: "M4 6a8 3 0 1016 0 8 3 0 10-16 0M4 6v12a8 3 0 0016 0V6M4 12a8 3 0 0016 0", work: "M10 6h10M10 12h10M10 18h10M3 6l1.500 1.500L7 5M3 12l1.500 1.500L7 11M3 18l1.500 1.500L7 17", help: "M12 21a9 9 0 100-18 9 9 0 000 18zM9.500 9.500a2.500 2.500 0 113.500 2.300c-.7.3-1 .8-1 1.700M12 17h.01",
    search: "M11 18a7 7 0 100-14 7 7 0 000 14zM16 16l5 5", undo: "M8 5L4 9l4 4M4 9h10a6 6 0 010 12h-3", redo: "M16 5l4 4-4 4M20 9H10a6 6 0 000 12h3",
    plus: "M12 5v14M5 12h14", menu: "M4 7h16M4 12h16M4 17h16", minus: "M5 12h14", fit: "M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5", close: "M6 6l12 12M18 6L6 18", down: "M6 9l6 6 6-6", up: "M6 15l6-6 6 6", left: "M15 6l-6 6 6 6", right: "M9 6l6 6-6 6",
    lock: "M6 11h12v9H6zM8.500 11V8a3.500 3.500 0 017 0v3", unlocked: "M6 11h12v9H6zM8.500 11V7a3.500 3.500 0 016.800-1.200",
    ruler: "M3 17L17 3l4 4L7 21zM7 13l2 2M10 10l2 2M13 7l2 2", trash: "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13", check: "M5 12l5 5 9-11", handle: "M9 7l-5 5 5 5M15 7l5 5-5 5", panel: "M4 5h16v14H4zM15 5v14", map: "M4 4h16v16H4zM9 9h6v5H9z", pen: "M4 20l1-5L16 4l4 4L9 19z", link: "M10 14a4 4 0 006 0l3-3a4 4 0 00-6-6l-1 1M14 10a4 4 0 00-6 0l-3 3a4 4 0 006 6l1-1",
  };
</script>
<svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d={P[name]} /></svg>
