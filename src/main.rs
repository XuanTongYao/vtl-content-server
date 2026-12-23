mod chunk;
mod ledger;
mod manifest;
mod processors;
mod signing;
mod site;
mod source;
mod verify;

fn main() -> anyhow::Result<()> {
    site::run()
}
