# Independent reference CDDL worker. JSON carries schema text and CBOR hex only;
# values are decoded directly as CBOR (including distinct byte/text strings).
require 'bundler/setup'
require 'cbor-diagnostic'
require 'cddl'
require 'json'

# cddl 0.12.14 appends diagnostic text across validate calls. Reset only
# diagnostics, not rules or verdict logic; otherwise recursive negative audits
# exhaust memory. This adapter is version-pinned and has a bounded-memory test.
class ReferenceParser < CDDL::Parser
  def validate(value, warnings = false)
    @last_message = +''
    super(value, warnings)
  end

  # cddl 0.12.14 map_check consumes a first matching key before testing its
  # upper bound, so *0 accidentally acts unbounded. Zero-occurrence members
  # consume nothing; retain keys for later members and the normal closure test.
  def map_check(data, remaining, members)
    super(data, remaining, members.reject { |r| r[0] == :member && r[2] == 0 })
  end
end

# A parsed schema takes over a thousand times its text: about 105 MB for all the
# contracts together (66 KB). Even a tiny one takes about 2.5 MB. Bound both the
# text and the number kept, so one worker stays near 1 GB.
CACHE_BYTES = 512 * 1024
CACHE_SCHEMAS = 256

STDOUT.sync = true
parsers = {}
STDIN.each_line do |line|
  begin
    request = JSON.parse(line)
    source = request.fetch('schema')
    parser = parsers.delete(source) || ReferenceParser.new(source)
    parser.rules # schema/tool errors must never become instance rejections
    parsers[source] = parser
    parsers.shift while parsers.size > CACHE_SCHEMAS ||
                        (parsers.size > 1 && parsers.each_key.sum(&:bytesize) > CACHE_BYTES)
    if request.fetch('op') == 'compile'
      response = {'ok' => true}
    elsif request['op'] == 'validate'
      hex = request.fetch('cbor_hex')
      raise ArgumentError, 'invalid CBOR hex' unless /\A(?:[0-9a-f]{2})*\z/.match?(hex)
      value = CBOR.decode([hex].pack('H*'))
      response = {'valid' => !!parser.validate(value, false)}
    else
      raise ArgumentError, 'unknown operation'
    end
  rescue StandardError => error
    response = {'error' => "#{error.class}: #{error.message}"}
  end
  puts JSON.generate(response)
end
