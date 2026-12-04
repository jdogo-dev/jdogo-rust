//go:build ignore

// Regenerates src/unicode_tables.rs: go run scripts/gen_unicode_tables.go > src/unicode_tables.rs

package main

import (
	"fmt"
	"strings"
	"unicode"
)

func ranges(name string, pred func(rune) bool) string {
	var b strings.Builder
	fmt.Fprintf(&b, "pub(crate) const %s: &[(u16, u16)] = &[\n", name)
	n := 0
	for r := rune(0); r <= 0xFFFF; r++ {
		if r >= 0xD800 && r <= 0xDFFF || !pred(r) {
			continue
		}
		s := r
		for r+1 <= 0xFFFF && !(r+1 >= 0xD800 && r+1 <= 0xDFFF) && pred(r+1) {
			r++
		}
		fmt.Fprintf(&b, "    (0x%04X, 0x%04X),\n", s, r)
		n++
	}
	b.WriteString("];\n")
	return b.String()
}

func main() {
	fmt.Printf("// Generated from Go %s's unicode tables (Unicode %s): BMP code units only, the classes\n", "1.22", unicode.Version)
	fmt.Println("// Java's Character.isLetter (L*), isDigit (Nd) and the space separators (Zs, Zl, Zp) use.")
	fmt.Println("// Do not edit by hand.")
	fmt.Println()
	fmt.Print(ranges("LETTER", unicode.IsLetter))
	fmt.Println()
	fmt.Print(ranges("DIGIT", func(r rune) bool { return unicode.Is(unicode.Nd, r) }))
	fmt.Println()
	fmt.Print(ranges("SPACE_SEPARATOR", func(r rune) bool { return unicode.In(r, unicode.Zs, unicode.Zl, unicode.Zp) }))
}
