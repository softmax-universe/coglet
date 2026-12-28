# The coglets that do Chrome tasks

`coglets.wasm` holds their program and `graph.json` says which ones there are, what each
may do and whom it may write to. Both are copies. The source is `coglets/chrome` in
softmax-universe/chromelet, at the commit below.

To update them, run `coglets/chrome/build.sh` there, copy the two files here, and
change the commit:

    chromelet a36e29bf31faa9285b3812cdb22a3214b7d333a7

Only builds with the feature `chrome-coglets` include them. They work when the app offers
`browser.task`; without it the planner uses its own Chrome tools.
