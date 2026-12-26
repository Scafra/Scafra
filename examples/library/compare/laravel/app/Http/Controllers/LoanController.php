<?php

namespace App\Http\Controllers;

use App\Models\Book;
use App\Services\LoanService;
use Illuminate\Http\Request;

class LoanController extends Controller
{
    public function store(Request $request, Book $book, LoanService $loans)
    {
        return $loans->lend($book, $request->user()->email);
    }
}
