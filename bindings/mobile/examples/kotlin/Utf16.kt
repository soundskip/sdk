/** Validate before entering UniFFI: failed string lowering can strand native allocations. */
fun checkedUtf16(value: String): String {
    var index = 0
    while (index < value.length) {
        val char = value[index]
        if (char.isHighSurrogate()) {
            require(index + 1 < value.length && value[index + 1].isLowSurrogate()) {
                "Unpaired UTF-16 surrogate"
            }
            index += 2
        } else {
            require(!char.isLowSurrogate()) { "Unpaired UTF-16 surrogate" }
            index++
        }
    }
    return value
}
