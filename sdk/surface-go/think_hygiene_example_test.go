package surface_test

import (
	"fmt"
	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

func ExampleThinkHygiene() {
	think := surface.NewThinkHygiene(100000)
	effects := 0
	dispatch := func(tool string, args []byte) error {
		// Admission precedes ALL caller effects, including attempted dispatch.
		if err := think.AdmitTool(tool, args); err != nil {
			return err
		}
		effects++
		return fmt.Errorf("downstream failed after entry")
	}
	_ = think.ChargeThinking(5) // first turn
	_ = dispatch("move", []byte(`{"x":1,"y":2}`))
	_ = think.ChargeThinking(3) // repair turn shares this same budget and history
	err := dispatch("move", []byte(`{"y":2,"x":1}`))
	fmt.Println("duplicate refused:", err == surface.ErrThinkDuplicate, "effects:", effects)
	recall, _ := think.Recall(0)
	fmt.Println(recall.Message())
	reply := ""
	published := ""
	stopped := false
	for _, chunk := range []string{"go ", "go ", "go "} {
		reply += chunk // always inspect the entire accumulated streaming reply
		decision, err := think.CheckReply(reply)
		if err != nil || decision == surface.ThinkReplyStop {
			stopped = true
			break
		}
	}
	// Publish only the finished reply after every check, never a streaming prefix.
	if !stopped {
		published = reply
	}
	fmt.Println("stopped:", think.State().Stopped, "withheld:", published == "")
	// Only a genuinely new think gets a new object. Never reset to retry.

	// Output:
	// duplicate refused: true effects: 1
	// Recall found nothing.
	// stopped: true withheld: true
}
