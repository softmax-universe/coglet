package surface_test

import (
	"fmt"
	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

func ExampleRenderReaderPerspective() {
	// The caller supplies only text and names appropriate to this reader. This
	// local renderer makes no visibility decision and never injects into a prompt.
	text := `{ann} met {bob}. {bob} said "{ann}" and thanked {ann}.`
	names := []surface.ReaderPerspectiveName{{ID: "ann", DisplayName: "Annie"}}
	for _, reader := range []string{"ann", "bob"} {
		rendered, err := surface.RenderReaderPerspective(text, reader, names)
		if err != nil {
			panic(err)
		} // No partial output is available on refusal.
		fmt.Println(rendered)
	}
	// Output:
	// You met bob. bob said "{ann}" and thanked you.
	// Annie met you. You said "{ann}" and thanked Annie.
}
