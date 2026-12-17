(function(){
  try{
    var t=localStorage.getItem('dp-theme');
    if(!t||t==='dark')t='midnight';
    else if(t==='light')t='arctic';
    else if(t==='nexus')t='clean';
    else if(t==='nexus-dark')t='clean-dark';
    var l=localStorage.getItem('dp-layout')||'command';
    var r=document.documentElement;
    r.setAttribute('data-theme',t);
    r.setAttribute('data-layout',l);
    r.setAttribute('data-color-scheme',(t==='arctic'||t==='clean'||t==='sandstone'||t==='paper')?'light':'dark');
  }catch(_){}
})();
