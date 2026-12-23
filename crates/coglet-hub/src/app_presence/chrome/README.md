# The coglets that do Chrome tasks

`coglets.wasm` holds their program and `graph.json` says which ones there are, what each
may do and whom it may write to. Both are copies. The source is `coglets/chrome` in
softmax-universe/chromelet, at the commit below.

To update them, run `coglets/chrome/build.sh` there, copy the two files here, and
change the commit:

    chromelet f373f741064c5fbdfbf63c41bf946864e3687795

Only builds with the feature `chrome-coglets` include them. They work when the app offers
`browser.task`; without it the planner uses its own Chrome tools.
