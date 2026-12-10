fn main() {
    let path = std::env::args().nth(1).unwrap();
    match lopdf::Document::load_metadata(&path) {
        Ok(m) => println!(
            "metadata ok: title={:?} author={:?} pages={}",
            m.title, m.author, m.page_count
        ),
        Err(e) => println!("metadata error: {e:?}"),
    }
    match lopdf::Document::load(&path) {
        Ok(d) => {
            let info = d
                .trailer
                .get(b"Info")
                .and_then(|o| o.as_reference())
                .and_then(|id| d.get_dictionary(id));
            println!(
                "load ok: info={:?}",
                info.map(|i| i.get(b"Title").ok().cloned())
            );
        }
        Err(e) => println!("load error: {e:?}"),
    }
}
