mod chunk;
mod ledger;
mod manifest;
mod signing;
mod site;
mod source;
mod verify;

fn main() -> anyhow::Result<()> {
    site::run()
}
