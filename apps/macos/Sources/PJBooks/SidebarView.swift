import SwiftUI

struct SidebarView: View {
    @EnvironmentObject private var store: LibraryStore

    var body: some View {
        List(selection: scopeBinding) {
            Section("Library") {
                Label("All Books", systemImage: "books.vertical").tag(Scope.all)
                Label("Untagged", systemImage: "tag.slash").tag(Scope.untagged)
            }
            Section("Tags") {
                if store.tags.isEmpty {
                    Text("Select books and choose Tag to label them.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                ForEach(store.tags, id: \.name) { tag in
                    Label(tag.name, systemImage: "tag")
                        .badge(Int(tag.count))
                        .tag(Scope.tag(tag.name))
                        .contextMenu {
                            Button("Tag Selected Books with “\(tag.name)”") {
                                store.bulkTag(store.selection, add: [tag.name], remove: [])
                            }
                            .disabled(store.selection.isEmpty)
                            Button("Remove “\(tag.name)” from Selected Books") {
                                store.bulkTag(store.selection, add: [], remove: [tag.name])
                            }
                            .disabled(store.selection.isEmpty)
                        }
                }
            }
            Section("Reading Status") {
                ForEach(Status.all, id: \.self) { status in
                    Label(Status.label(status), systemImage: icon(status)).tag(Scope.status(status))
                }
                Label("No Status", systemImage: "circle.dashed").tag(Scope.status(Status.unset))
            }
            Section("Formats") {
                ForEach(store.formats, id: \.self) { format in
                    Label(format.uppercased(), systemImage: "doc").tag(Scope.format(format))
                }
            }
        }
        .listStyle(.sidebar)
    }

    /// `List(selection:)` wants an optional; never let the sidebar go blank.
    private var scopeBinding: Binding<Scope?> {
        Binding(get: { store.scope }, set: { if let scope = $0 { store.scope = scope } })
    }

    private func icon(_ status: String) -> String {
        switch status {
        case "unread": "book.closed"
        case "reading": "book"
        case "finished": "checkmark.circle"
        case "paused": "pause.circle"
        default: "circle"
        }
    }
}
