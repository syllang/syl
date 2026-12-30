" Configure g:assembly_profile and g:assembly_out before sourcing.
" SYLC and CPU_LAB are inherited from the editing session.
function! s:Assembly(arguments) abort
  let l:cmd = [get(g:, 'assembly_bin', 'syl-assembly'), a:arguments[0],
        \ g:assembly_profile] + a:arguments[1:]
  let l:output = system(join(map(l:cmd, 'shellescape(v:val)'), ' ') . ' 2>&1')
  if v:shell_error
    throw 'assembly: ' . l:output
  endif
  return l:output
endfunction

function! AssemblyComplete(findstart, base) abort
  if a:findstart
    return match(getline('.')[:col('.') - 2], '[a-zA-Z0-9_.]*$')
  endif
  return sort(keys(json_decode(s:Assembly(['complete', a:base]))))
endfunction

function! s:Declaration(key) abort
  let l:file = expand('%:p')
  let l:root = fnamemodify(g:assembly_out, ':p')
  if stridx(l:file, l:root) == 0
    let l:defs = json_decode(s:Assembly(['definition', g:assembly_out,
          \ strpart(l:file, strlen(l:root)), string(line('.'))]))
  else
    let l:defs = json_decode(s:Assembly(['complete', a:key]))
  endif
  if !has_key(l:defs, a:key)
    throw 'Select a declaration from ' . string(keys(l:defs))
  endif
  let l:pos = l:defs[a:key]
  execute 'edit ' . fnameescape(fnamemodify(g:assembly_profile, ':p:h') . '/' . l:pos.file)
  call cursor(l:pos.line, l:pos.column)
endfunction

function! s:Rename(old, new) abort
  if !empty(getbufinfo({'bufmodified': 1}))
    throw 'Save buffers before renaming a package symbol'
  endif
  echo s:Assembly(['rename', g:assembly_out, a:old, a:new])
  checktime
endfunction

command! -nargs=1 AssemblyDefinition call <SID>Declaration(<q-args>)
command! -nargs=+ AssemblyRename call <SID>Rename(<f-args>)
command! -nargs=1 AssemblyExplain echo <SID>Assembly(['explain', <q-args>])
command! AssemblyBuild echo <SID>Assembly(['build', g:assembly_out])
augroup syl_assembly
  autocmd!
  autocmd BufEnter *.profile,*.pkg setlocal omnifunc=AssemblyComplete
augroup END
