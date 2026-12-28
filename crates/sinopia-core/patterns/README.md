# Hyphenation data

The four UTF-8 source files are from the [TeX hyph-utf8 project](https://github.com/hyphenation/tex-hyphen/tree/master/hyph-utf8/tex/generic/hyph-utf8/patterns/tex).
The filenames omit the upstream hyph- prefix. Each header includes attribution,
distribution terms and the language's minimum left and right fragments.
The US English file permits distribution with its notice preserved. British
English, French and Spanish carry MIT notices. Keep those notices with
redistributions of the compiled patterns.

Cargo compiles these checked-in sources offline. The build script accepts the
literal patterns and exception lists in these files only. Review the header,
syntax, minima, footprint and example words before changing a dictionary.
Update the hyphenated page cache version when breaks change.
