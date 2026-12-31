import { createRoot } from "react-dom/client";
import { overwriteGetLocale } from "@/paraglide/runtime.js";
import "@/css/tailwind.css";
import { Gallery } from "./Gallery";
import { galleryFetch } from "./backend";
import "./gallery.css";

globalThis.fetch = galleryFetch;
overwriteGetLocale(() => "en");
const root = document.getElementById("root");
if (!root) throw new Error("gallery.html has no #root");
createRoot(root).render(<Gallery />);
