// SPDX-License-Identifier: AGPL-3.0-or-later

//! Inspect without output, or publish if a destination was supplied.
use concat_host::kaipai;
use std::path::Path;

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let draft = args.next().ok_or("kaipai DRAFT [DESTINATION [NAME]]")?;
    let prepared = kaipai::prepare(Path::new(&draft))?;
    if let Some(folder) = args.next() {
        let name = args.next();
        if args.next().is_some() {
            return Err("Too many arguments".into());
        }
        let project = prepared.publish(&folder, name.as_deref())?;
        println!("{}", project.path);
    } else {
        println!("{}", prepared.report())
    }
    Ok(())
}
