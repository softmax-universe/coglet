/// Refusals from the local renderer. No partial output is returned.
public enum ReaderPerspectiveError: Swift.Error, Sendable, Equatable {
    case invalidReader
    case invalidID
    case nameTooLarge
    case tooManyBindings
    case duplicateID
    case inputTooLarge
    case outputTooLarge
}

/// One caller-supplied reader-local name. An array preserves duplicate IDs and
/// canonically equivalent but byte-distinct spellings for render-time validation.
public struct ReaderPerspectiveName: Sendable, Equatable {
    public let id: String
    public let displayName: String

    public init(id: String, displayName: String) {
        self.id = id
        self.displayName = displayName
    }

    public static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.id.utf8.elementsEqual(rhs.id.utf8)
            && lhs.displayName.utf8.elementsEqual(rhs.displayName.utf8)
    }
}

/// Pure point-of-view rendering of explicit `{id}` references, not recall,
/// storage, membership, authorization or prose generation. The caller owns the
/// input and this reader's name bindings. No I/O, clock or global state is used.
///
/// IDs are nonempty, at most 128 UTF-8 bytes, and matched without normalization
/// or case folding. Names may be empty and are at most 256 bytes. At most 256
/// bindings, 16384 input bytes and 65536 output bytes are accepted, inclusively.
/// All excesses throw, never truncate. Valid unquoted reference IDs also obey
/// the ID bound; quoted or malformed text is literal, not an ID to validate.
///
/// A reference ends at the next `}` and is valid only if nonempty and containing
/// neither `{` nor `"`. Malformed openers are copied and scanning resumes at the
/// next byte (so an inner valid opener can still render). Unescaped double quotes
/// protect everything through their closing quote, or the end of input. A quote
/// is escaped exactly when preceded by an odd backslash run. Replacement names
/// are opaque: never reparsed or markup-escaped. Self renders as `You` only at
/// the start of the rendered output or after `. `, `! ` or `? `; otherwise `you`.
public enum ReaderPerspective {
    public static let maximumIDBytes = 128
    public static let maximumNameBytes = 256
    public static let maximumBindings = 256
    public static let maximumInputBytes = 16384
    public static let maximumOutputBytes = 65536

    public static func render(
        text: String, reader: String, names: [ReaderPerspectiveName] = []
    ) throws -> String {
        guard !reader.isEmpty, reader.utf8.count <= maximumIDBytes else {
            throw ReaderPerspectiveError.invalidReader
        }
        guard text.utf8.count <= maximumInputBytes else { throw ReaderPerspectiveError.inputTooLarge }
        guard names.count <= maximumBindings else { throw ReaderPerspectiveError.tooManyBindings }
        var lookup: [[UInt8]: [UInt8]] = [:]
        for binding in names {
            guard !binding.id.isEmpty, binding.id.utf8.count <= maximumIDBytes else {
                throw ReaderPerspectiveError.invalidID
            }
            guard binding.displayName.utf8.count <= maximumNameBytes else {
                throw ReaderPerspectiveError.nameTooLarge
            }
            let key = Array(binding.id.utf8)
            guard lookup.updateValue(Array(binding.displayName.utf8), forKey: key) == nil else {
                throw ReaderPerspectiveError.duplicateID
            }
        }
        let input = Array(text.utf8)
        let selfID = Array(reader.utf8)
        var output: [UInt8] = []
        var position = 0
        var quoted = false
        var oddSlashes = false
        while position < input.count {
            let byte = input[position]
            if byte == 34 && !oddSlashes { quoted.toggle() }
            oddSlashes = byte == 92 ? !oddSlashes : false
            if byte == 123 && !quoted {
                var end = position + 1
                var valid = true
                while end < input.count && input[end] != 125 {
                    if input[end] == 123 || input[end] == 34 { valid = false }
                    end += 1
                }
                if end < input.count && end > position + 1 && valid {
                    guard end - position - 1 <= maximumIDBytes else { throw ReaderPerspectiveError.invalidID }
                    let id = Array(input[(position + 1)..<end])
                    let replacement: [UInt8]
                    if id == selfID {
                        let boundary = output.isEmpty || (output.count >= 2 && output.last == 32
                            && [UInt8(46), 33, 63].contains(output[output.count - 2]))
                        replacement = Array((boundary ? "You" : "you").utf8)
                    } else {
                        replacement = lookup[id] ?? id
                    }
                    guard replacement.count <= maximumOutputBytes - output.count else {
                        throw ReaderPerspectiveError.outputTooLarge
                    }
                    output.append(contentsOf: replacement)
                    position = end + 1
                    oddSlashes = false
                    continue
                }
            }
            guard output.count < maximumOutputBytes else { throw ReaderPerspectiveError.outputTooLarge }
            output.append(byte)
            position += 1
        }
        // ASCII delimiters never split a UTF-8 scalar; all copied/replacement
        // ranges originated as valid Swift Strings, so decoding preserves bytes.
        return String(decoding: output, as: UTF8.self)
    }
}
