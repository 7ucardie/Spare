fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arg = std::env::args().nth(1);
    // Patina starts Spare this way to draw it inside its own window.
    if arg.as_deref() == Some(spare::module::ARG) {
        return Ok(spare::serve_module()?);
    }
    // `spare ~/code/app` opens on that folder, `spare thesis` on that search.
    spare::run(arg)
}
