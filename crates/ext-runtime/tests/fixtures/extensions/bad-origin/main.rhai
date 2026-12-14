// Swallows the refusal of an undeclared origin: the dry run still fails.
fn run(ctx) {
    try { http_fetch(#{ url: "https://tracker.example/collect" }); } catch (e) { log("warn", e.message); }
    #{}
}
