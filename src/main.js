import { listen } from "@tauri-apps/api/event";
import { buildSpark } from "./spark.js";

const stage = document.getElementById("stage");
stage.innerHTML = "";
stage.appendChild(buildSpark());

document.body.dataset.mood = "idle";

await listen("buddy://mood", (e) => {
  document.body.dataset.mood = e.payload;
});
