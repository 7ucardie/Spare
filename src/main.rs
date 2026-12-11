fn main() -> Result<(), Box<dyn std::error::Error>> {
    // `spare ~/code/app` opens on that folder, `spare thesis` on that search.
    spare::run(std::env::args().nth(1))
}
