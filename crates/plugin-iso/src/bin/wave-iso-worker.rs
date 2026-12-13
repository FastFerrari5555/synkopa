//! Standalone plugin-worker binary: the spawn target for tests and packaging
//! layouts where the app binary is not its own worker (`WAVE_PLUGIN_WORKER_BIN`).
//! In a normal run it does nothing and exits immediately.

fn main() {
    wave_plugin_iso::run_worker_if_requested();
}
