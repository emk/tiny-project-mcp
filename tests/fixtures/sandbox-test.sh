# tinysandbox-projects-mcp sandbox test script
#
# Exercises core sandbox builtins and outputs accumulated results to
# /output.txt. Each section is delimited by "=== SECTION NAME ==="
# lines, and the Rust test verifies the expected strings appear.
#
# Commands that use stdin (grep, sort, uniq, head, tail, wc, sed)
# operate on files created by earlier echo commands. The script avoids
# unsupported shell constructs like globs, heredocs, subshells,
# backticks, brace expansion, and background operators.
#
# Known tinysandbox quirks worked around here:
#   - `head` / `tail` don't accept the GNU shortcut `-N` flag;
#     use `-n N` instead.
#   - `set` is **not** a shell builtin at all — there is no `set -e`
#     (errexit), `set -u` (nounset), or `set -o pipefail`.  Running
#     `set` produces "command not found" (exit 127).
#        * Defaults (confirmed by source inspection) are the opposite:
#          - Errors never abort execution (no errexit).
#          - Unset variables silently expand to empty string (no nounset).
#          - Pipeline exit code is the last stage only (no pipefail).

OUTPUT=/output.txt

# Clear the output file.
> $OUTPUT

# ==================== echo ====================
echo "=== echo ===" >> $OUTPUT
echo "hello from echo" >> $OUTPUT
echo -n "no newline here" >> $OUTPUT
echo "" >> $OUTPUT

# ==================== true / false / && / || ====================
echo "=== true/false ===" >> $OUTPUT
true && echo "true works" >> $OUTPUT
false; echo "false exit: $?" >> $OUTPUT

# ==================== mkdir / ls (empty) ====================
echo "=== mkdir/ls ===" >> $OUTPUT
mkdir /subdir
ls /subdir >> $OUTPUT

# ==================== touch ====================
echo "=== touch ===" >> $OUTPUT
touch /subdir/a.txt /subdir/b.txt
ls /subdir >> $OUTPUT

# ==================== cp / mv ====================
echo "=== cp/mv ===" >> $OUTPUT
cp /subdir/a.txt /subdir/a_copy.txt
ls /subdir >> $OUTPUT
mv /subdir/a_copy.txt /subdir/a_moved.txt
ls /subdir >> $OUTPUT

# ==================== rm ====================
echo "=== rm ===" >> $OUTPUT
rm /subdir/b.txt
ls /subdir >> $OUTPUT

# ==================== cat ====================
echo "=== cat ===" >> $OUTPUT
echo "first line" > /cat_test.txt
echo "second line" >> /cat_test.txt
cat /cat_test.txt >> $OUTPUT

# ==================== grep ====================
echo "=== grep ===" >> $OUTPUT
echo "apple" > /fruits.txt
echo "banana" >> /fruits.txt
echo "cherry" >> /fruits.txt
echo "apricot" >> /fruits.txt
grep "ap" /fruits.txt >> $OUTPUT

# ==================== head / tail ====================
echo "=== head/tail ===" >> $OUTPUT
echo "line 1" > /data.txt
echo "line 2" >> /data.txt
echo "line 3" >> /data.txt
echo "line 4" >> /data.txt
echo "line 5" >> /data.txt
head -n 3 /data.txt >> $OUTPUT
tail -n 2 /data.txt >> $OUTPUT

# ==================== sort / uniq ====================
echo "=== sort/uniq ===" >> $OUTPUT
echo "cherry" > /letters.txt
echo "apple" >> /letters.txt
echo "banana" >> /letters.txt
echo "apple" >> /letters.txt
sort /letters.txt >> $OUTPUT
sort /letters.txt | uniq >> $OUTPUT

# ==================== wc ====================
echo "=== wc ===" >> $OUTPUT
wc -l /fruits.txt >> $OUTPUT
cat /fruits.txt | wc -l >> $OUTPUT

# ==================== sed ====================
echo "=== sed ===" >> $OUTPUT
echo "hello world" > /greeting.txt
sed 's/world/universe/' /greeting.txt >> $OUTPUT

# ==================== extract single line ====================
# Verify that the sandbox can extract a specific line from a file
# by line number. This is needed for ReadError::FirstLineExceedsLimit,
# whose hint tells the user how to read a line that exceeds 50 KB.
echo "=== extract-single-line ===" >> $OUTPUT
echo "line one" > /sed_test.txt
echo "line two" >> /sed_test.txt
echo "line three" >> /sed_test.txt
# Extract line 2 (1-indexed):
js -e 'var f=require("fs");var lines=f.readFileSync("/sed_test.txt","utf8").split("\n");console.log(lines[1]);' >> $OUTPUT
# Extract line 2, truncated to 500 bytes (simulates 50 KB cap):
js -e 'var f=require("fs");var lines=f.readFileSync("/sed_test.txt","utf8").split("\n");console.log(lines[1].substring(0,500));' >> $OUTPUT

# ==================== which ====================
echo "=== which ===" >> $OUTPUT
which ls >> $OUTPUT
which cat >> $OUTPUT

# ==================== jq ====================
echo "=== jq ===" >> $OUTPUT
echo '{"name":"test","count":42}' > /data.json
jq '.name' /data.json >> $OUTPUT
jq '.count' /data.json >> $OUTPUT

# ==================== js (JavaScript) ====================
echo "=== js ===" >> $OUTPUT
echo 'console.log("hello from js");' > /hello.js
js /hello.js >> $OUTPUT
js -e 'console.log("inline js works");' >> $OUTPUT

# ==================== marker ====================
echo "=== DONE ===" >> $OUTPUT
