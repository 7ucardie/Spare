# Spare: flows

How the common questions go, step by step, with the names of the menus and dialogs as they are in the app. The diagrams are [Mermaid](https://mermaid.js.org), which GitHub draws.

## If this disk died now, what would be lost?

```mermaid
flowchart TD
    A["Open Spare"] --> B["Headline: Time Machine<br/>set up and recent?"]
    B -- "not set up or old" --> C["Backup › Open Time Machine Settings"]
    B -- "dates hidden" --> D["Backup › Open Full Disk Access Settings"]
    B -- "fine" --> E["Folders, At risk first"]
    E --> F["Select an At risk folder › Why"]
    F --> G{"Why?"}
    G -- "excluded from Time Machine" --> C
    G -- "commits not pushed" --> H["Open Terminal Here › git push"]
    G -- "no backup in a while" --> I["Backup › Back Up Now…<br/>(dialog)"]
```

## Is this repository safe to delete?

```mermaid
flowchart TD
    A["View › Repositories Only"] --> B["Git column: Pushed, No remote,<br/>or what is unpushed, changed, stashed"]
    B --> C{"Pushed and clean?"}
    C -- "yes" --> D["Inspect in RustDU › Move to Trash…"]
    C -- "no" --> E["Inspect in Hangar:<br/>the project, its branch and agent"]
```

## From a script

```mermaid
flowchart LR
    A["spare-cli --at-risk"] --> T["Time Machine headline,<br/>and a verdict per folder"]
    B["spare-cli --json"] --> T
```

## In Patina

```mermaid
flowchart LR
    S["Spare: a folder"] -- "Inspect in RustDU" --> D["RustDU scans that folder"]
    S -- "Inspect in Hangar<br/>(a git repository)" --> H["Hangar on that project"]
```
