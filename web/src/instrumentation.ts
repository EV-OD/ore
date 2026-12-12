/** Runs once when the server starts. */
export async function register() {
  if (process.env.NEXT_RUNTIME !== "nodejs") return;
  // keep the engine's change captures in step with the database (see server/capture.ts)
  const { startCaptureSync } = await import("./server/capture");
  startCaptureSync();
}
